//! Keeps every drive's latest scan in memory, and runs new scans.

use crate::fast::{Fault, Helper};
use crate::settings::{save_json, without, Settings};
use disklens_core::apps::Answers;
use disklens_core::clean::{self, Candidate};
use disklens_core::history::{History, WORTH_NOTING};
use disklens_core::index::{self, ScanInfo};
use disklens_core::journal::{Journal, Trail};
use disklens_core::places::{within, Places};
use disklens_core::recycle;
use disklens_core::{list_volumes, refresh, scan, volume, win};
use disklens_core::{Progress, RefreshError, ScanError, Tree, Volume};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const SLOWER: &str =
    "The fast scan wasn't possible this time, so this took longer. Your numbers are complete.";

#[derive(Clone)]
pub struct Scanned {
    pub info: ScanInfo,
    pub tree: Tree,
    /// What the user chose not to see, if this is a scan as shown.
    pub left_out: u64,
}

#[derive(Clone, Default)]
pub enum Work {
    #[default]
    Idle,
    /// Reading the saved scan at start-up.
    Loading,
    /// Queued behind another drive on the same physical disk.
    Waiting(Arc<Progress>),
    Scanning(Arc<Progress>),
    /// Rereading only what changed, which takes a few seconds at most.
    Refreshing(Arc<Progress>),
}

#[derive(Clone, Default)]
pub struct Drive {
    /// The whole scan, which refreshes and saving go by.
    pub full: Option<Arc<Scanned>>,
    /// The scan as the window shows it, without what the user left out.
    pub scanned: Option<Arc<Scanned>>,
    /// What changed since then. With it, a refresh can replace a full scan.
    pub trail: Option<Arc<Trail>>,
    pub work: Work,
    /// Something the user should know about the last attempt. Anything after
    /// a line break is a reason for those who want one.
    pub problem: Option<String>,
}

/// How to bring a drive up to date.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Reread what changed if that is possible, or else everything.
    Best,
    /// Reread what changed, or leave it as it is.
    QuickOnly,
    Full,
}

pub type Offer = (Volume, Candidate);

/// How a clean-up is going, or how the last one went.
#[derive(Clone, Default, serde::Serialize)]
pub struct Cleaning {
    pub running: bool,
    pub stop: bool,
    pub done: usize,
    pub total: usize,
    pub now: String,
    pub moved: u64,
    /// How many suggestions were moved, at least in part.
    pub count: usize,
    pub left: Vec<Left>,
}

/// Something in the Recycle Bin that came from here.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Moved {
    pub drive: String,
    pub title: String,
    pub place: String,
    pub in_bin: String,
    /// Cleared on the Files page, because there is another one like it.
    #[serde(default)]
    pub copy: bool,
}

/// Something that stayed where it was, and why.
#[derive(Clone, serde::Serialize)]
pub struct Left {
    pub title: String,
    pub path: String,
    pub why: String,
    pub bytes: u64,
}

impl Drive {
    /// `left_out` must be read while the drives are locked, or a change in
    /// Settings at the same moment could be missed.
    fn set(&mut self, full: Arc<Scanned>, root: &str, left_out: &[String]) {
        self.scanned = Some(without(&full, root, left_out));
        self.full = Some(full);
    }

    /// Edits the scan itself after something on the drive was changed.
    fn change(
        &mut self,
        root: &str,
        left_out: &[String],
        f: impl FnOnce(&mut Tree, &mut Option<Arc<Trail>>),
    ) {
        // Let go of first, or the whole scan would have to be copied.
        self.scanned = None;
        if let Some(mut full) = self.full.take() {
            f(&mut Arc::make_mut(&mut full).tree, &mut self.trail);
            self.set(full, root, left_out);
        }
    }
}

#[derive(Default)]
pub struct Store {
    data: PathBuf,
    /// By volume ID, so a changed drive letter doesn't lose anything.
    drives: Mutex<BTreeMap<String, Drive>>,
    /// What the window was last offered. It can only act on these, by number.
    /// The first number names the list, so an older list can't be used.
    offers: Mutex<(u64, Vec<Offer>)>,
    cleaning: Mutex<Cleaning>,
    /// What was moved to the Recycle Bin and can be put back, until the bin is
    /// emptied. Kept between starts.
    moved: Mutex<Vec<Moved>>,
    /// Which app a folder belongs to, where the user corrected it.
    answers: Mutex<Answers>,
    settings: Mutex<Settings>,
    /// Which app everything belongs to, kept until something changes.
    pub facts: crate::facts::Kept,
    /// The last look for files that are the same.
    pub copies: crate::copies::Kept,
    /// When each drive's space in use was last noted, and how much it was.
    noted: Mutex<HashMap<String, (i64, u64)>>,
    /// Held while scanning: one drive at a time per physical disk.
    disks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

const ANSWERS: &str = "answers.json";
const MOVED: &str = "moved.json";
/// How far a file table on disk may be behind, in Windows file time: ten
/// minutes. Windows writes changes out within seconds.
const BEHIND: i64 = 10 * 60 * 10_000_000;
/// How often to read Windows' change log while the app is open. It holds an
/// hour or more even on a busy drive.
const FOLLOW: Duration = Duration::from_secs(30);
/// Every how many of those to save how far we got.
const KEEP: u32 = 10;

impl Store {
    pub fn new(data: PathBuf) -> Self {
        let read = std::fs::read(data.join(ANSWERS)).unwrap_or_default();
        let moved = std::fs::read(data.join(MOVED)).unwrap_or_default();
        Store {
            settings: Mutex::new(Settings::load(&data)),
            data,
            answers: Mutex::new(serde_json::from_slice(&read).unwrap_or_default()),
            moved: Mutex::new(serde_json::from_slice(&moved).unwrap_or_default()),
            ..Default::default()
        }
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<String, Drive>> {
        self.drives.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn edit(&self, id: &str, f: impl FnOnce(&mut Drive)) {
        f(self.lock().entry(id.to_string()).or_default());
    }

    pub fn drive(&self, id: &str) -> Drive {
        self.lock().get(id).cloned().unwrap_or_default()
    }

    /// Drives connected now, each with what we know about it.
    pub fn connected(&self) -> Vec<(Volume, Drive)> {
        list_volumes()
            .into_iter()
            .map(|v| (self.drive(&v.id), v))
            .map(|(d, v)| (v, d))
            .collect()
    }

    fn index_file(&self, id: &str) -> PathBuf {
        self.data.join(format!("{id}.dlx"))
    }

    fn trail_file(&self, id: &str) -> PathBuf {
        self.data.join(format!("{id}.trail"))
    }

    /// The folder sizes kept from every scan.
    pub fn history(&self) -> Option<History> {
        History::open(&self.data.join("history.db")).ok()
    }

    /// Loads earlier scans in the background so the window opens at once, then
    /// brings them up to date where that is quick.
    pub fn load_saved(self: &Arc<Self>) {
        for v in list_volumes() {
            let file = self.index_file(&v.id);
            if !file.exists() {
                continue;
            }
            self.edit(&v.id, |d| d.work = Work::Loading);
            let store = self.clone();
            std::thread::spawn(move || {
                let got = index::load(&file).map(|(info, tree)| {
                    let trail = index::load_trail(&store.trail_file(&v.id), info.mark)
                        .and_then(|t| caught_up(t, &v.root));
                    let left_out = 0;
                    (
                        Scanned {
                            info,
                            tree,
                            left_out,
                        },
                        trail,
                    )
                });
                let quick = matches!(got, Ok((_, Some(_))));
                store.edit(&v.id, |d| {
                    d.work = Work::Idle;
                    match got {
                        Ok((scanned, trail)) => {
                            d.set(Arc::new(scanned), &v.root, &store.left_out());
                            d.trail = trail.map(Arc::new);
                        }
                        Err(_) => {
                            d.problem = Some("The saved scan was damaged. Scan again.".into())
                        }
                    }
                });
                if quick {
                    store.scan(&[v.root], How::QuickOnly);
                }
            });
        }
        let store = self.clone();
        std::thread::spawn(move || {
            if let Some(h) = store.history() {
                let _ = h.thin_notes(now());
            }
            store.note_used();
            let mut n = 0u32;
            loop {
                n = n.wrapping_add(1);
                std::thread::sleep(FOLLOW);
                store.follow();
                store.note_used();
                if n.is_multiple_of(KEEP) {
                    store.save_trails();
                }
            }
        });
    }

    /// Notes what changed on every drive since the last look, so that a
    /// refresh still works after Windows' own log has moved on.
    fn follow(&self) {
        for v in list_volumes() {
            // Short enough to hold the lock: a few thousand entries at most.
            self.edit(&v.id, |d| {
                if matches!(d.work, Work::Idle) {
                    if let Some(t) = d.trail.take() {
                        let t = Arc::try_unwrap(t).unwrap_or_else(|t| (*t).clone());
                        d.trail = caught_up(t, &v.root).map(Arc::new);
                    }
                }
            });
        }
    }

    /// Notes how much is in use on each drive, for the graph. Only when that
    /// moved, or once an hour to show that it did not.
    fn note_used(&self) {
        let mut noted = self.noted.lock().unwrap_or_else(|e| e.into_inner());
        let now = now();
        let worth = |v: &Volume| {
            noted.get(&v.id).is_none_or(|&(at, used)| {
                now - at >= 3600 || v.used().abs_diff(used) >= WORTH_NOTING
            })
        };
        let drives: Vec<Volume> = list_volumes().into_iter().filter(worth).collect();
        if drives.is_empty() {
            return;
        }
        let Some(history) = self.history() else {
            return;
        };
        for v in drives {
            if history.note(&v.id, now, v.used()).is_ok() {
                noted.insert(v.id.clone(), (now, v.used()));
            }
        }
    }

    fn save_trails(&self) {
        let all: Vec<_> = self
            .lock()
            .iter()
            .filter_map(|(id, d)| {
                let mark = d.full.as_ref()?.info.mark;
                Some((id.clone(), mark, d.trail.clone()?))
            })
            .collect();
        for (id, mark, trail) in all {
            let _ = index::save_trail(&self.trail_file(&id), mark, &trail);
        }
    }

    /// Call when the app closes: the next start can carry on from here.
    pub fn close(&self) {
        self.follow();
        self.note_used();
        self.save_trails();
    }

    pub fn scan(self: &Arc<Self>, roots: &[String], how: How) {
        for (v, progress) in self.take_up(roots, |_| true) {
            let store = self.clone();
            std::thread::spawn(move || {
                store.in_turn(&v, || store.scan_one(&v, &progress, how));
            });
        }
    }

    /// Marks these drives as about to be scanned, unless they already are.
    fn take_up(&self, roots: &[String], fits: fn(&Volume) -> bool) -> Vec<(Volume, Arc<Progress>)> {
        let mut mine = Vec::new();
        let all = list_volumes().into_iter();
        for v in all.filter(|v| roots.contains(&v.root) && fits(v)) {
            let progress = Arc::new(Progress::default());
            self.edit(&v.id, |d| {
                if matches!(d.work, Work::Idle) {
                    d.work = Work::Waiting(progress.clone());
                    d.problem = None;
                    mine.push((v.clone(), progress));
                }
            });
        }
        mine
    }

    /// Runs a scan once no other uses the same disk, and notes how it went.
    fn in_turn(&self, v: &Volume, run: impl FnOnce() -> Option<String>) {
        let disk = {
            let key = v.disk.map_or_else(|| v.id.clone(), |n| n.to_string());
            let mut disks = self.disks.lock().unwrap_or_else(|e| e.into_inner());
            disks.entry(key).or_default().clone()
        };
        let _turn = disk.lock().unwrap_or_else(|e| e.into_inner());
        let problem = std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
            .unwrap_or_else(|_| Some("The scan hit an unexpected error.".into()));
        self.edit(&v.id, |d| {
            d.work = Work::Idle;
            d.problem = problem;
        });
    }

    /// Scans these drives in full with a helper that Windows makes an
    /// administrator, if the user agrees. Drives without a file table are
    /// scanned the normal way. `owner` is the window to ask in front of.
    pub fn scan_fast(self: &Arc<Self>, roots: &[String], owner: isize) {
        let ntfs = |v: &Volume| v.file_system == "NTFS";
        let mine = self.take_up(roots, ntfs);
        self.scan(roots, How::Full);
        if mine.is_empty() {
            return;
        }
        let store = self.clone();
        std::thread::spawn(move || {
            let helper = Helper::start(owner);
            for (v, progress) in mine {
                store.in_turn(&v, || match &helper {
                    Ok(h) => store.scan_with(h, &v, &progress),
                    // They said no, which is an answer and not a problem.
                    Err(Fault::Refused | Fault::Cancelled) => None,
                    Err(Fault::Failed(why)) => store.slowly(&v, &progress, why),
                });
            }
        });
    }

    fn scan_with(&self, helper: &Helper, v: &Volume, progress: &Arc<Progress>) -> Option<String> {
        if progress.cancel.load(Relaxed) {
            return None;
        }
        let (start, moment) = (Instant::now(), win::now());
        self.edit(&v.id, |d| d.work = Work::Scanning(progress.clone()));
        let tree = match helper.read(&v.root, progress) {
            Ok(t) => t,
            Err(Fault::Failed(why)) => return self.slowly(v, progress, &why),
            Err(_) => return None,
        };
        // The table on the disk can be a little behind. What changed lately is
        // read again the normal way, which takes a moment.
        let trail = Journal::open(&v.root).and_then(|log| Trail::since(&log, moment - BEHIND).ok());
        let Some(trail) = trail else {
            return self.slowly(v, progress, "Windows has no list of recent changes.");
        };
        // The counts so far stand for the whole drive.
        let rest = Progress::default();
        match refresh(&tree, &trail, &v.scan_options(), &rest) {
            Ok(t) => self.keep(v, t, None, start),
            Err(e) => self.slowly(v, progress, &e.to_string()),
        }
    }

    /// Falls back to the normal scan, and says so once that is done.
    fn slowly(&self, v: &Volume, progress: &Arc<Progress>, why: &str) -> Option<String> {
        for n in [&progress.bytes, &progress.files, &progress.dirs] {
            n.store(0, Relaxed);
        }
        let problem = self.scan_one(v, progress, How::Full);
        // Nothing is complete if the user stopped it.
        let stopped = progress.cancel.load(Relaxed);
        problem.or((!stopped).then(|| format!("{SLOWER}\n{why}")))
    }

    /// Scans a drive, or only what changed on it. Returns anything worth telling.
    fn scan_one(&self, v: &Volume, progress: &Arc<Progress>, how: How) -> Option<String> {
        let start = Instant::now();
        let options = v.scan_options();
        let have = self.drive(&v.id);
        let mut quick = None;
        if let (Some(old), Some(trail), true) = (&have.full, &have.trail, how != How::Full) {
            self.edit(&v.id, |d| d.work = Work::Refreshing(progress.clone()));
            match refresh(&old.tree, trail, &options, progress) {
                Ok(tree) => quick = Some((tree, old.info.full_at)),
                Err(RefreshError::Scan(ScanError::Cancelled)) => return None,
                Err(RefreshError::Scan(e)) => return Some(e.to_string()),
                // That won't do, so look at everything instead.
                Err(RefreshError::NoLog | RefreshError::LogTooShort | RefreshError::Astray) => {
                    self.edit(&v.id, |d| d.trail = None);
                }
            }
        }
        if quick.is_none() && how == How::QuickOnly {
            return None;
        }
        let (tree, full_at) = match quick {
            Some((tree, full_at)) => (tree, Some(full_at)),
            None => {
                self.edit(&v.id, |d| d.work = Work::Scanning(progress.clone()));
                match scan(&v.root, &options, progress) {
                    Ok(t) => (t, None),
                    Err(ScanError::Cancelled) => return None,
                    Err(e) => return Some(e.to_string()),
                }
            }
        };
        self.keep(v, tree, full_at, start)
    }

    /// Shows a new scan, then saves it. Returns anything worth telling.
    fn keep(
        &self,
        v: &Volume,
        mut tree: Tree,
        full_at: Option<i64>,
        start: Instant,
    ) -> Option<String> {
        // The same letter could now be a different drive.
        let now = volume::volume(&v.root).filter(|n| n.id == v.id);
        let Some(now) = now else {
            return Some(ScanError::DriveGone.to_string());
        };
        let scanned_at = crate::store::now();
        let trail = tree.trail.take().map(Arc::new);
        let info = ScanInfo {
            volume_id: v.id.clone(),
            scanned_at,
            took_ms: start.elapsed().as_millis() as u64,
            used: now.used(),
            full_at: full_at.unwrap_or(scanned_at),
            mark: trail.as_ref().map_or_else(Default::default, |t| t.upto),
        };
        let left_out = 0;
        let done = Arc::new(Scanned {
            info,
            tree,
            left_out,
        });
        self.edit(&v.id, |d| {
            d.set(done.clone(), &v.root, &self.left_out());
            d.trail = trail.clone();
        });

        let saved = index::save(&self.index_file(&v.id), &done.info, &done.tree);
        if let Some(t) = trail {
            // Without it the next start needs a full scan, and nothing worse.
            let _ = index::save_trail(&self.trail_file(&v.id), done.info.mark, &t);
        }
        let kept = History::open(&self.data.join("history.db")).and_then(|mut h| {
            h.record(&done.info, &done.tree)?;
            h.thin(&done.info.volume_id, scanned_at)
        });
        match (saved, kept) {
            (Ok(_), Ok(_)) => None,
            (Err(e), _) => Some(format!("Scanned, but the result could not be saved: {e}")),
            (_, Err(e)) => Some(format!("Scanned, but the history could not be saved: {e}")),
        }
    }

    /// Works out fresh suggestions and remembers them for [`Store::clean`].
    /// Returns the list with its number.
    pub fn offer(&self) -> (u64, Vec<Offer>) {
        let places = Places::of_this_pc();
        let left_out = self.left_out();
        let mut all = Vec::new();
        for (v, d) in self.connected() {
            if let Some(s) = d.scanned {
                let found = offers(&s.tree, &v.root, &places, &left_out);
                all.extend(found.into_iter().map(|c| (v.clone(), c)));
            }
        }
        let mut offers = self.offers.lock().unwrap_or_else(|e| e.into_inner());
        *offers = (offers.0 + 1, all);
        offers.clone()
    }

    pub fn settings(&self) -> Settings {
        self.settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn left_out(&self) -> Vec<String> {
        self.settings().left_out()
    }

    /// Saves these settings, and shows every scan the way they ask for.
    pub fn set_settings(&self, new: Settings) -> Result<(), String> {
        let was = self.left_out();
        {
            let mut now = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            new.save(&self.data)?;
            *now = new;
        }
        if was != self.left_out() {
            for v in list_volumes() {
                self.edit(&v.id, |d| {
                    if let Some(full) = d.full.clone() {
                        d.set(full, &v.root, &self.left_out());
                    }
                });
            }
        }
        Ok(())
    }

    pub fn answers(&self) -> Answers {
        self.answers
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    /// Remembers whose folder this is. An empty name means no app's, and
    /// `None` goes back to what DiskLens works out itself.
    pub fn answer(&self, path: &str, app: Option<&str>) -> Result<(), String> {
        let path = path.to_lowercase();
        let mut answers = self.answers.lock().unwrap_or_else(|e| e.into_inner());
        let mut next = answers.clone();
        match app {
            Some(name) => next.insert(path, name.trim().chars().take(80).collect()),
            None => next.remove(&path),
        };
        save_json(&self.data, ANSWERS, &next)?;
        *answers = next;
        Ok(())
    }

    pub fn progress(&self) -> Cleaning {
        self.cleaning
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    pub fn report(&self, f: impl FnOnce(&mut Cleaning)) {
        f(&mut self.cleaning.lock().unwrap_or_else(|e| e.into_inner()));
    }

    /// Runs a clean-up of `total` things in the background, unless one is
    /// going on already or any of these drives is being scanned.
    pub fn start_cleaning(
        self: &Arc<Self>,
        total: usize,
        drives: &[Volume],
        run: impl FnOnce(&Store) + Send + 'static,
    ) -> Result<(), String> {
        let idle = |v: &Volume| matches!(self.drive(&v.id).work, Work::Idle);
        if !drives.iter().all(idle) {
            return Err("Wait for the scan to finish first.".into());
        }
        {
            let mut c = self.cleaning.lock().unwrap_or_else(|e| e.into_inner());
            if c.running {
                return Err("A clean-up is already running.".into());
            }
            *c = Cleaning {
                running: true,
                total,
                ..Default::default()
            };
        }
        let store = self.clone();
        std::thread::spawn(move || {
            let run = std::panic::AssertUnwindSafe(|| run(&store));
            if std::panic::catch_unwind(run).is_err() {
                store.report(|c| {
                    c.left.push(Left {
                        title: "The clean-up stopped early".into(),
                        path: String::new(),
                        why: "An unexpected error. Anything already moved is in the Recycle Bin."
                            .into(),
                        bytes: 0,
                    })
                });
            }
            store.report(|c| c.running = false);
        });
        Ok(())
    }

    /// Moves the chosen suggestions to the Recycle Bin, one at a time.
    pub fn clean(self: &Arc<Self>, list: u64, chosen: &[usize]) -> Result<(), String> {
        let mut offers = self.offers.lock().unwrap_or_else(|e| e.into_inner());
        let jobs: Vec<Offer> = chosen
            .iter()
            .filter_map(|&n| offers.1.get(n).cloned())
            .collect();
        if offers.0 != list || jobs.is_empty() || jobs.len() != chosen.len() {
            return Err("The list has changed. Check it and try again.".into());
        }
        let drives: Vec<Volume> = jobs.iter().map(|j| j.0.clone()).collect();
        self.start_cleaning(jobs.len(), &drives, |store| store.clean_all(jobs))?;
        // Whatever was offered is used up, so nothing can be sent twice.
        offers.1.clear();
        Ok(())
    }

    fn clean_all(&self, jobs: Vec<Offer>) {
        let places = Places::of_this_pc();
        let bin = recycle::Recycler::new();
        let mut touched = std::collections::BTreeSet::new();
        for (v, c) in jobs {
            if self.progress().stop {
                break;
            }
            self.report(|p| p.now = c.title.clone());
            let keep = |why: String, bytes: u64| {
                let (title, path) = (c.title.clone(), c.path.clone());
                self.report(|p| {
                    p.left.push(Left {
                        title,
                        path,
                        why,
                        bytes,
                    })
                });
            };
            match (&bin, clean::targets(&c, &places, v.file_system == "NTFS")) {
                (Err(e), _) => keep(e.to_string(), c.bytes),
                (_, Err(why)) => keep(why, c.bytes),
                (Ok(bin), Ok(targets)) => {
                    let (gone, stuck) = self.move_all(bin, &v, &c, &targets);
                    if !gone.is_empty() {
                        self.forget(&v, gone);
                        touched.insert(v.id.clone());
                        self.report(|p| p.count += 1);
                    }
                    for (why, (n, bytes)) in stuck {
                        let why = match targets.len() {
                            1 => why,
                            all => format!("{n} of {all} items stayed. {why}"),
                        };
                        keep(why, bytes);
                    }
                }
            }
            self.report(|p| p.done += 1);
        }
        self.save_scans(touched.iter());
    }

    /// Keeps the saved scans in step, so the map is right after a restart.
    pub fn save_scans<'a>(&self, ids: impl Iterator<Item = &'a String>) {
        for id in ids {
            if let Some(s) = self.drive(id).full {
                let _ = index::save(&self.index_file(id), &s.info, &s.tree);
            }
        }
        self.save_trails();
    }

    /// Returns what was moved, with sizes, and how many items and bytes stayed
    /// for each reason.
    #[allow(clippy::type_complexity)]
    fn move_all(
        &self,
        bin: &recycle::Recycler,
        v: &Volume,
        c: &Candidate,
        targets: &[String],
    ) -> (Vec<(String, u64)>, BTreeMap<String, (usize, u64)>) {
        let scanned = self.drive(&v.id).scanned;
        let whole = scanned
            .as_ref()
            .and_then(|s| clean::lookup(&s.tree, &v.root, &c.path).map(|id| (s, id)));
        let (mut gone, mut stuck) = (Vec::new(), BTreeMap::<_, (usize, u64)>::new());
        // A cache can be hundreds of files. Saving the list after each one
        // would take longer than moving them.
        let mut saved = Instant::now();
        for (n, path) in targets.iter().enumerate() {
            if self.progress().stop {
                break;
            }
            if targets.len() > 1 {
                let now = format!("{}, {} of {}", c.title, n + 1, targets.len());
                self.report(|p| p.now = now);
            }
            let bytes = match whole {
                _ if *path == c.path => c.bytes,
                Some((s, id)) => clean::size_of(&s.tree, id, path).0,
                None => 0,
            };
            match bin.recycle(path) {
                Ok(in_bin) => {
                    let moved = Moved {
                        drive: v.root.clone(),
                        title: c.title.clone(),
                        place: path.clone(),
                        in_bin,
                        copy: false,
                    };
                    let save = saved.elapsed().as_millis() > 300;
                    self.change_moved(save, |all| all.push(moved));
                    if save {
                        saved = Instant::now();
                    }
                    self.report(|p| p.moved += bytes);
                    gone.push((path.clone(), bytes));
                }
                Err(recycle::Kept::Gone) => {}
                Err(e) => {
                    let (n, left) = stuck.entry(e.to_string()).or_default();
                    (*n, *left) = (*n + 1, *left + bytes);
                }
            }
        }
        if !gone.is_empty() {
            self.keep_moved(|_| {});
        }
        (gone, stuck)
    }

    /// Moves what was just recycled from its old place in the scan to the bin.
    pub fn forget(&self, v: &Volume, gone: Vec<(String, u64)>) {
        self.edit(&v.id, |d| {
            d.change(&v.root, &self.left_out(), |tree, trail| {
                let bytes = gone.iter().map(|g| g.1).sum();
                let (mut dirs, mut files) = (Vec::new(), Vec::new());
                for (path, bytes) in gone {
                    if let Some(id) = clean::lookup(tree, &v.root, &path) {
                        dirs.push(id);
                    } else if let Some((up, name)) = clean::split(&path) {
                        let up = clean::lookup(tree, &v.root, up);
                        files.extend(up.map(|id| (id, name.to_string(), bytes)));
                    }
                }
                tree.forget(&dirs);
                if !files.is_empty() {
                    tree.forget_loose(&files);
                }
                if let Some(bin) = clean::lookup(tree, &v.root, &bin_folder(&v.root)) {
                    let recount = tree.credit(bin, bytes);
                    if let Some(t) = trail {
                        Arc::make_mut(t).folders.insert(recount);
                    }
                }
            });
        });
    }

    pub fn keep_moved(&self, f: impl FnOnce(&mut Vec<Moved>)) {
        self.change_moved(true, f);
    }

    fn change_moved(&self, save: bool, f: impl FnOnce(&mut Vec<Moved>)) {
        let mut all = self.moved.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut all);
        if save {
            // Without this file the Recycle Bin itself can still put things back.
            let _ = save_json(&self.data, MOVED, &*all);
        }
    }

    /// How many things cleared here are still in the Recycle Bin of this drive,
    /// or only the copies among them.
    pub fn undoable(&self, root: &str, copies: bool) -> usize {
        let all = self.moved.lock().unwrap_or_else(|e| e.into_inner());
        things(
            all.iter()
                .filter(|m| m.drive == root && (m.copy || !copies))
                .filter(|m| std::path::Path::new(&m.in_bin).exists()),
        )
    }

    /// Puts everything that was cleared on these drives back where it was, or
    /// only the copies among it. Returns how many things are back, and what
    /// stayed in the Recycle Bin.
    pub fn put_back(
        self: &Arc<Self>,
        roots: &[String],
        copies: bool,
    ) -> Result<(usize, Vec<Left>), String> {
        if self.progress().running {
            return Err("Wait for the clean-up to finish first.".into());
        }
        let (mut back, mut left) = (Vec::new(), BTreeMap::<_, (usize, Left)>::new());
        let mut mine = Vec::new();
        self.keep_moved(|all| {
            let (take, keep) = std::mem::take(all)
                .into_iter()
                .partition(|m: &Moved| roots.contains(&m.drive) && (m.copy || !copies));
            (mine, *all) = (take, keep);
        });
        let mut touched: Vec<String> = Vec::new();
        let mut again = Vec::new();
        for m in mine {
            if !touched.contains(&m.drive) {
                touched.push(m.drive.clone());
            }
            match recycle::put_back(&m.in_bin, &m.place) {
                Ok(()) => back.push(m),
                Err(why) => {
                    // One line for a cache, however many files it is.
                    let own = if m.copy {
                        m.place.clone()
                    } else {
                        String::new()
                    };
                    let (n, _) = left
                        .entry((m.title.clone(), why.clone(), own))
                        .or_insert_with(|| {
                            let (title, path) = (m.title.clone(), m.place.clone());
                            (
                                0,
                                Left {
                                    title,
                                    path,
                                    why,
                                    bytes: 0,
                                },
                            )
                        });
                    *n += 1;
                    // Still in the bin, so it can be tried again.
                    if std::path::Path::new(&m.in_bin).exists() {
                        again.push(m);
                    }
                }
            }
        }
        if !again.is_empty() {
            self.keep_moved(|all| all.extend(again));
        }
        self.scan(&touched, How::QuickOnly);
        let left = left.into_values().map(|(n, l)| match n {
            1 => l,
            n => Left {
                why: format!("{n} items did not go back. {}", l.why),
                ..l
            },
        });
        Ok((things(back.iter()), left.collect()))
    }

    pub fn stop_cleaning(&self) {
        self.report(|c| c.stop = true);
    }

    /// Deletes everything in these drives' Recycle Bins for good. `seen` is how
    /// many items each held when the user agreed.
    pub fn empty_bins(&self, seen: &[(String, u64)]) -> Result<(), String> {
        if self.progress().running {
            return Err("Wait for the clean-up to finish first.".into());
        }
        let mut problems = Vec::new();
        for v in list_volumes() {
            let Some((_, items)) = seen.iter().find(|s| s.0 == v.root) else {
                continue;
            };
            if recycle::bin(&v.root).map(|b| b.1) != Some(*items) {
                problems.push(format!(
                    "The Recycle Bin on {} has changed since you looked. Check it and try again.",
                    &v.root[..2]
                ));
                continue;
            }
            if let Err(e) = recycle::empty_bin(&v.root) {
                problems.push(e);
                continue;
            }
            self.keep_moved(|all| all.retain(|m| m.drive != v.root));
            self.edit(&v.id, |d| {
                d.change(&v.root, &self.left_out(), |tree, _| {
                    if let Some(bin) = clean::lookup(tree, &v.root, &bin_folder(&v.root)) {
                        tree.forget(&[bin]);
                    }
                });
            });
            if let Some(s) = self.drive(&v.id).full {
                let _ = index::save(&self.index_file(&v.id), &s.info, &s.tree);
            }
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join(" "))
        }
    }

    pub fn stop(&self, root: &str) {
        let Some(v) = volume::volume(root) else {
            return;
        };
        if let Work::Waiting(p) | Work::Scanning(p) | Work::Refreshing(p) = self.drive(&v.id).work {
            p.cancel.store(true, Relaxed);
        }
    }
}

/// What could be cleared. Nothing that holds a place the user left out, since
/// clearing it would take that place along.
pub fn offers(tree: &Tree, root: &str, places: &Places, left_out: &[String]) -> Vec<Candidate> {
    let mut found = clean::find(tree, root, places);
    found.retain(|c| !left_out.iter().any(|o| within(o, &c.path)));
    found
}

/// The trail with everything up to now, or `None` if Windows' log has a gap.
fn caught_up(mut trail: Trail, root: &str) -> Option<Trail> {
    trail.follow(&Journal::open(root)?).ok()?;
    Some(trail)
}

/// Seconds since 1970.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// How many things these are to the user: each copy, and each cache or group
/// as a whole, however many files it was.
fn things<'a>(moved: impl Iterator<Item = &'a Moved>) -> usize {
    let (mut copies, mut groups) = (0, std::collections::BTreeSet::new());
    for m in moved {
        if m.copy {
            copies += 1;
        } else {
            groups.insert((&m.drive, &m.title));
        }
    }
    copies + groups.len()
}

fn bin_folder(root: &str) -> String {
    format!("{root}$Recycle.Bin")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A folder in place of a drive. Windows knows no drive there, so a scan
    /// that gets to the end says that the drive is gone.
    #[test]
    fn a_stopped_scan_is_never_called_complete() {
        let dir = std::env::temp_dir().join(format!("disklens-slower-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("drive")).unwrap();
        let store = Store::new(dir.join("data"));
        let v = Volume {
            root: format!("{}\\", dir.join("drive").display()),
            id: "test".into(),
            label: String::new(),
            file_system: "NTFS".into(),
            total: 0,
            free: 0,
            disk: None,
            spinning: false,
        };
        let progress = Arc::new(Progress::default());
        let done = store.slowly(&v, &progress, "why");
        progress.cancel.store(true, Relaxed);
        let stopped = store.slowly(&v, &progress, "why");
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(done, Some(ScanError::DriveGone.to_string()));
        assert_eq!(stopped, None);
    }

    #[test]
    fn what_could_not_be_put_back_can_be_tried_again() {
        let data = std::env::temp_dir().join(format!("disklens-undo-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        // There, but refused, because this is no Recycle Bin.
        let there = data.join("$Rthere");
        std::fs::write(&there, "x").unwrap();
        let item = |drive: &str, title: &str, in_bin: &Path| {
            let place = data.join(title);
            serde_json::json!({ "drive": drive, "title": title, "place": place, "in_bin": in_bin })
        };
        // No drive has these names, so nothing is scanned afterwards.
        let all = [
            item("one", "refused", &there),
            item("one", "emptied", &data.join("$Rgone")),
            item("two", "other drive", &there),
        ];
        save_json(&data, MOVED, &all).unwrap();

        for refused in [2, 1] {
            // Read again each time, as after a restart.
            let store = Arc::new(Store::new(data.clone()));
            let (back, left) = store.put_back(&["one".into()], false).unwrap();
            assert_eq!((back, left.len()), (0, refused));
            assert_eq!(
                (store.undoable("one", false), store.undoable("two", false)),
                (1, 1)
            );
        }
        assert!(there.exists());
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_cache_of_many_files_is_one_thing() {
        let data = std::env::temp_dir().join(format!("disklens-many-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let there = data.join("$Rthere");
        std::fs::write(&there, "x").unwrap();
        let item = |title: &str, n: u32, copy: bool| serde_json::json!({ "drive": "one", "title": title, "place": format!("{n}"), "in_bin": there, "copy": copy });
        let mut all: Vec<_> = (0..40).map(|n| item("shader cache", n, false)).collect();
        all.extend([
            item("npm", 50, false),
            item("a.jpg", 60, true),
            item("a.jpg", 61, true),
        ]);
        save_json(&data, MOVED, &all).unwrap();
        let store = Arc::new(Store::new(data.clone()));
        assert_eq!(
            (store.undoable("one", false), store.undoable("one", true)),
            (4, 2)
        );
        // Refused, because this is no Recycle Bin: one line for the cache.
        let (back, left) = store.put_back(&["one".into()], false).unwrap();
        assert_eq!((back, left.len()), (0, 4));
        assert!(left
            .iter()
            .any(|l| l.why.starts_with("40 items did not go back.")));
        assert_eq!(store.undoable("one", false), 4);
        std::fs::remove_dir_all(data).unwrap();
    }
}
