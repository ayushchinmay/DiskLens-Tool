//! Keeps every drive's latest scan in memory, and runs new scans.

use crate::fast::{Fault, Helper};
use crate::settings::{is_left_out, load_json, save_json, without, Settings};
use disklens_core::apps::Answers;
use disklens_core::clean::{self, Candidate};
use disklens_core::history::{is_damaged, History, WORTH_NOTING};
use disklens_core::index::{self, ScanInfo};
use disklens_core::journal::{Journal, Trail};
use disklens_core::places::{within, Places};
use disklens_core::recycle;
use disklens_core::registry;
use disklens_core::{list_volumes, refresh, scan, volume, win};
use disklens_core::{Progress, RefreshError, ScanError, Tree, Volume};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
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
    /// Another number whenever `scanned` changes.
    pub edition: u64,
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
    /// How many notes were taken out of the registry.
    pub entries: usize,
    pub left: Vec<Left>,
}

/// Something in the Recycle Bin that came from here.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct Moved {
    /// The letter it had, such as `C:\`. Registry entries are on no drive.
    pub drive: String,
    /// The drive itself, since letters can change. Empty from older versions.
    #[serde(default)]
    pub volume: String,
    pub title: String,
    pub place: String,
    pub in_bin: String,
    /// Cleared on the Files page, because there is another one like it.
    #[serde(default)]
    pub copy: bool,
    /// Taken out of the registry. `in_bin` is its backup then.
    #[serde(default)]
    pub registry: bool,
}

impl Moved {
    fn is_on(&self, root: &str, id: &str) -> bool {
        if self.registry {
            false
        } else if self.volume.is_empty() || id.is_empty() {
            self.drive == root
        } else {
            self.volume == id
        }
    }

    /// Where it is in the bin, and where it was, with the letter of today.
    fn paths(&self, root: &str) -> (String, String) {
        let now = |path: &str| match path.strip_prefix(self.drive.as_str()) {
            Some(rest) if !self.registry => format!("{root}{rest}"),
            _ => path.to_string(),
        };
        (now(&self.in_bin), now(&self.place))
    }

    fn is_there(&self, root: &str) -> bool {
        std::path::Path::new(&self.paths(root).0).exists()
    }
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
        static NEXT: AtomicU64 = AtomicU64::new(1);
        self.edition = NEXT.fetch_add(1, Relaxed);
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
    /// Something is being moved, put back or deleted. One at a time, and no
    /// scan begins meanwhile.
    busy: Arc<AtomicBool>,
    /// The window is gone, so whatever is going on should come to an end.
    closing: AtomicBool,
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
    pub uninstalling: crate::uninstall::Kept,
    /// When each drive's space in use was last noted, and how much it was.
    noted: Mutex<HashMap<String, (i64, u64)>>,
    /// Held while scanning: one drive at a time per physical disk.
    disks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

/// Lets the next one begin when it is dropped.
struct Turn(Arc<AtomicBool>);
impl Drop for Turn {
    fn drop(&mut self) {
        self.0.store(false, Relaxed);
    }
}

pub const CHANGED: &str = "The list has changed. Check it and try again.";
const WAIT: &str = "Wait for the clean-up to finish first.";
const ANSWERS: &str = "answers.json";
const MOVED: &str = "moved.json";
const BACKUPS: &str = "registry";
/// How long a backup of registry entries is kept. The window says so too.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How far a file table on disk may be behind, in Windows file time: ten
/// minutes. Windows writes changes out within seconds.
const BEHIND: i64 = 10 * 60 * 10_000_000;
/// How often to read Windows' change log while the app is open. It holds an
/// hour or more even on a busy drive.
const FOLLOW: Duration = Duration::from_secs(30);
/// Every how many of those to save how far we got.
const KEEP: u32 = 10;
/// How long a clean-up gets to come to an end when the app closes.
const FINISH: Duration = Duration::from_secs(10);

impl Store {
    pub fn new(data: PathBuf) -> Self {
        Store {
            settings: Mutex::new(Settings::load(&data)),
            answers: Mutex::new(load_json(&data, ANSWERS)),
            moved: Mutex::new(load_json(&data, MOVED)),
            data,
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
        self.with_history(|_| Ok(())).ok().map(|h| h.0)
    }

    /// Opens the history and does something with it. If the file turns out to
    /// be damaged, it is put aside and a new one begins.
    fn with_history<T>(
        &self,
        run: impl Fn(&mut History) -> rusqlite::Result<T>,
    ) -> rusqlite::Result<(History, T)> {
        let file = self.data.join("history.db");
        let all = || {
            let mut h = History::open(&file)?;
            let done = run(&mut h)?;
            Ok((h, done))
        };
        all().or_else(|e| {
            if !is_damaged(&e) || std::fs::rename(&file, self.data.join("history.bad.db")).is_err()
            {
                return Err(e);
            }
            for more in ["history.db-wal", "history.db-shm"] {
                let _ = std::fs::remove_file(self.data.join(more));
            }
            all()
        })
    }

    /// Loads earlier scans in the background so the window opens at once, then
    /// brings them up to date where that is quick.
    pub fn load_saved(self: &Arc<Self>) {
        self.load_new();
        let store = self.clone();
        std::thread::spawn(move || {
            store.tidy_backups();
            store.tidy_moved();
            if let Some(h) = store.history() {
                let _ = h.thin_notes(now());
            }
            store.note_used();
            let mut n = 0u32;
            loop {
                n = n.wrapping_add(1);
                std::thread::sleep(FOLLOW);
                store.load_new();
                store.follow();
                store.note_used();
                if n.is_multiple_of(KEEP) {
                    store.save_trails();
                }
            }
        });
    }

    /// Loads the saved scans of drives that were not connected before.
    pub fn load_new(self: &Arc<Self>) {
        for v in list_volumes() {
            let file = self.index_file(&v.id);
            {
                let mut drives = self.lock();
                if drives.contains_key(&v.id) || !file.exists() {
                    continue;
                }
                drives.entry(v.id.clone()).or_default().work = Work::Loading;
            }
            let store = self.clone();
            std::thread::spawn(move || {
                let got = index::load(&file).map(|(info, mut tree)| {
                    // The drive can have another letter since.
                    tree.root = win::wide(&v.root);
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
    }

    /// A new file for a backup of registry entries.
    pub fn backup_file(&self, name: &str) -> Result<PathBuf, String> {
        let folder = self.data.join(BACKUPS);
        std::fs::create_dir_all(&folder)
            .map_err(|e| format!("The backup could not be saved: {e}"))?;
        Ok(crate::free_name(&folder, name, "reg"))
    }

    fn tidy_backups(&self) {
        let all = std::fs::read_dir(self.data.join(BACKUPS));
        for e in all.into_iter().flatten().flatten() {
            let age = e.metadata().and_then(|m| m.modified()).map(|t| t.elapsed());
            let old = matches!(age, Ok(Ok(age)) if age > KEPT);
            if old && e.path().extension().is_some_and(|x| x == "reg") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }

    /// Notes that registry entries were taken out, with their backup in `file`.
    pub fn took_out(&self, title: &str, file: &std::path::Path, entries: usize) {
        let _ = self.keep_moved(|all| {
            all.push(Moved {
                drive: String::new(),
                volume: String::new(),
                title: title.into(),
                place: "Registry".into(),
                in_bin: file.to_string_lossy().into_owned(),
                copy: false,
                registry: true,
            })
        });
        self.report(|p| p.entries += entries);
    }

    /// Forgets what is no longer in the Recycle Bin, because it was emptied
    /// some other way. What is on a drive that isn't connected stays.
    fn tidy_moved(&self) {
        let here = list_volumes();
        let gone = |m: &Moved| {
            if m.registry {
                return !m.is_there("");
            }
            let on = here.iter().find(|v| m.is_on(&v.root, &v.id));
            on.is_some_and(|v| !m.is_there(&v.root))
        };
        let all = self.moved.lock().unwrap_or_else(|e| e.into_inner());
        let some = all.iter().any(gone);
        drop(all);
        if some {
            let _ = self.keep_moved(|all| all.retain(|m| !gone(m)));
        }
    }

    /// Notes what changed on every drive since the last look, so that a
    /// refresh still works after Windows' own log has moved on.
    fn follow(&self) {
        for v in list_volumes() {
            let d = self.drive(&v.id);
            let (Work::Idle, Some(old)) = (&d.work, d.trail) else {
                continue;
            };
            // Read without the lock, so that the window never waits for a disk.
            let new = caught_up((*old).clone(), &v.root).map(Arc::new);
            self.edit(&v.id, |d| {
                let same = d.trail.as_ref().is_some_and(|t| Arc::ptr_eq(t, &old));
                if same && matches!(d.work, Work::Idle) {
                    d.trail = new;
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

    /// Call when the app closes: the next start can carry on from here. Lets a
    /// clean-up finish what it is moving and note it down.
    pub fn close(&self) {
        self.closing.store(true, Relaxed);
        self.stop_cleaning();
        let start = Instant::now();
        while self.busy.load(Relaxed) && start.elapsed() < FINISH {
            std::thread::sleep(Duration::from_millis(30));
        }
        self.follow();
        self.note_used();
        self.save_trails();
    }

    pub fn scan(self: &Arc<Self>, roots: &[String], how: How) {
        for (v, progress) in self.take_up(roots, |_| true) {
            let store = self.clone();
            std::thread::spawn(move || {
                store.in_turn(&v, &progress, || store.scan_one(&v, &progress, how));
            });
        }
    }

    /// Rereads what changed on every scanned drive, and waits for that.
    pub fn catch_up(self: &Arc<Self>) {
        const LONG: Duration = Duration::from_secs(30);
        let some = self.connected().into_iter().filter(|d| d.1.full.is_some());
        let roots: Vec<String> = some.map(|(v, _)| v.root).collect();
        self.scan(&roots, How::QuickOnly);
        let start = Instant::now();
        let soon = |d: &Drive| matches!(d.work, Work::Waiting(_) | Work::Refreshing(_));
        while self.lock().values().any(soon) && start.elapsed() < LONG {
            std::thread::sleep(Duration::from_millis(50));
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
    fn in_turn(&self, v: &Volume, progress: &Progress, run: impl FnOnce() -> Option<String>) {
        let problem = self.on_disk(v, progress, run).unwrap_or_else(Some);
        self.finish(v, problem);
    }

    fn finish(&self, v: &Volume, problem: Option<String>) {
        self.edit(&v.id, |d| {
            d.work = Work::Idle;
            d.problem = problem;
        });
    }

    /// Waits for other scans of the same disk, and for anything being moved.
    fn on_disk<T>(
        &self,
        v: &Volume,
        progress: &Progress,
        run: impl FnOnce() -> T,
    ) -> Result<T, String> {
        let disk = {
            let key = v.disk.map_or_else(|| v.id.clone(), |n| n.to_string());
            let mut disks = self.disks.lock().unwrap_or_else(|e| e.into_inner());
            disks.entry(key).or_default().clone()
        };
        let _turn = disk.lock().unwrap_or_else(|e| e.into_inner());
        while self.busy.load(Relaxed) && !progress.cancel.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(run))
            .map_err(|_| "The scan hit an unexpected error.".into())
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
                let got = store.on_disk(&v, &progress, || match &helper {
                    Ok(h) => store.scan_with(h, &v, &progress),
                    // They said no, which is an answer and not a problem.
                    Err(Fault::Refused | Fault::Cancelled) => Ok(None),
                    Err(Fault::Failed(why)) => Err(why.clone()),
                });
                match got {
                    Ok(Ok(problem)) => store.finish(&v, problem),
                    Err(problem) => store.finish(&v, Some(problem)),
                    // On its own, so that the next drive needn't wait for it.
                    Ok(Err(why)) => {
                        store.edit(&v.id, |d| d.work = Work::Waiting(progress.clone()));
                        let store = store.clone();
                        std::thread::spawn(move || {
                            store.in_turn(&v, &progress, || store.slowly(&v, &progress, &why));
                        });
                    }
                }
            }
        });
    }

    /// Returns anything worth telling, or why it has to be done the slow way.
    fn scan_with(
        &self,
        helper: &Helper,
        v: &Volume,
        progress: &Arc<Progress>,
    ) -> Result<Option<String>, String> {
        if progress.cancel.load(Relaxed) {
            return Ok(None);
        }
        let (start, moment) = (Instant::now(), win::now());
        self.edit(&v.id, |d| d.work = Work::Scanning(progress.clone()));
        let tree = match helper.read(&v.root, progress) {
            Ok(t) => t,
            Err(Fault::Failed(why)) => return Err(why),
            Err(_) => return Ok(None),
        };
        // The table on the disk can be a little behind. What changed lately is
        // read again the normal way, which takes a moment.
        let trail = Journal::open(&v.root).and_then(|log| Trail::since(&log, moment - BEHIND).ok());
        let trail = trail.ok_or("Windows has no list of recent changes.")?;
        // The counts so far stand for the whole drive.
        let rest = Progress::default();
        let tree = refresh(&tree, &trail, &v.scan_options(), &rest).map_err(|e| e.to_string())?;
        Ok(self.keep(v, tree, None, start))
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
        let same_letter = |s: &&Arc<Scanned>| s.tree.root == win::wide(&v.root);
        let full = have.full.as_ref().filter(same_letter);
        if let (Some(old), Some(trail), true) = (full, &have.trail, how != How::Full) {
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
        if let (Some(t), true) = (trail, saved.is_ok()) {
            // Without it the next start needs a full scan, and nothing worse.
            let _ = index::save_trail(&self.trail_file(&v.id), done.info.mark, &t);
        }
        let kept = self.with_history(|h| {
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

    fn turn(&self) -> Result<Turn, String> {
        match self.busy.swap(true, Relaxed) {
            true => Err(WAIT.into()),
            false => Ok(Turn(self.busy.clone())),
        }
    }

    /// Runs a clean-up of `total` things in the background, unless one is
    /// going on already or any of these drives is being scanned.
    pub fn start_cleaning(
        self: &Arc<Self>,
        total: usize,
        drives: &[Volume],
        run: impl FnOnce(&Store) + Send + 'static,
    ) -> Result<(), String> {
        let turn = self.turn()?;
        let idle = |v: &Volume| matches!(self.drive(&v.id).work, Work::Idle);
        if !drives.iter().all(idle) {
            return Err("Wait for the scan to finish first.".into());
        }
        self.report(|c| {
            *c = Cleaning {
                running: true,
                total,
                ..Default::default()
            }
        });
        let store = self.clone();
        std::thread::spawn(move || {
            let run = std::panic::AssertUnwindSafe(|| run(&store));
            if std::panic::catch_unwind(run).is_err() {
                store.stayed(
                    "The clean-up stopped early",
                    "An unexpected error. Anything already moved is in the Recycle Bin.",
                );
            }
            if let Err(why) = store.keep_moved(|_| {}) {
                store.stayed(
                    "The list for putting things back",
                    &format!("{why}. After you close DiskLens Tool, use the Recycle Bin itself."),
                );
            }
            drop(turn);
            store.report(|c| c.running = false);
        });
        Ok(())
    }

    fn stayed(&self, title: &str, why: &str) {
        self.report(|c| {
            c.left.push(Left {
                title: title.into(),
                path: String::new(),
                why: why.into(),
                bytes: 0,
            })
        });
    }

    /// Moves the chosen suggestions to the Recycle Bin, one at a time.
    pub fn clean(self: &Arc<Self>, list: u64, chosen: &[usize]) -> Result<(), String> {
        let mut offers = self.offers.lock().unwrap_or_else(|e| e.into_inner());
        let jobs: Vec<Offer> = chosen
            .iter()
            .filter_map(|&n| offers.1.get(n).cloned())
            .collect();
        if offers.0 != list || jobs.is_empty() || jobs.len() != chosen.len() {
            return Err(CHANGED.into());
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

    /// Notes that something on the drive `v` was moved to the Recycle Bin, or
    /// else why it stayed. Says whether it was moved.
    pub fn went(
        &self,
        v: Option<&Volume>,
        title: &str,
        path: &str,
        bytes: u64,
        copy: bool,
        result: Result<String, String>,
    ) -> bool {
        let moved = match (result, v) {
            (Ok(in_bin), Some(v)) => {
                // Saved once more at the end, where a problem is told.
                let _ = self.keep_moved(|all| {
                    all.push(Moved {
                        drive: v.root.clone(),
                        volume: v.id.clone(),
                        title: title.into(),
                        place: path.into(),
                        in_bin,
                        copy,
                        registry: false,
                    })
                });
                true
            }
            (result, _) => {
                let (title, path) = (title.into(), path.into());
                let why = result.err().unwrap_or_default();
                self.report(|p| {
                    p.left.push(Left {
                        title,
                        path,
                        why,
                        bytes,
                    })
                });
                false
            }
        };
        self.report(|p| {
            p.done += 1;
            if moved {
                p.moved += bytes;
                p.count += 1;
            }
        });
        moved
    }

    /// Takes everything that [`went`](Self::went) out of the scans of these
    /// drives, and saves those.
    pub fn forget_all(&self, drives: &[Volume], gone: BTreeMap<usize, Vec<(String, u64)>>) {
        let ids: Vec<&String> = gone.keys().map(|&n| &drives[n].id).collect();
        for (n, things) in gone {
            self.forget(&drives[n], things);
        }
        self.save_scans(ids.into_iter());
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
        let inside = scanned.as_ref().and_then(|s| {
            let id = clean::lookup(&s.tree, &v.root, &c.path)?;
            Some(clean::Inside::of(&s.tree, id))
        });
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
            let bytes = match &inside {
                _ if *path == c.path => c.bytes,
                Some(i) => i.size(path).0,
                None => 0,
            };
            match bin.recycle(path) {
                Ok(in_bin) => {
                    let moved = Moved {
                        drive: v.root.clone(),
                        volume: v.id.clone(),
                        title: c.title.clone(),
                        place: path.clone(),
                        in_bin,
                        copy: false,
                        registry: false,
                    };
                    let save = saved.elapsed().as_millis() > 300;
                    let _ = self.change_moved(save, |all| all.push(moved));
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

    pub fn keep_moved(&self, f: impl FnOnce(&mut Vec<Moved>)) -> Result<(), String> {
        self.change_moved(true, f)
    }

    fn change_moved(&self, save: bool, f: impl FnOnce(&mut Vec<Moved>)) -> Result<(), String> {
        let mut all = self.moved.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut all);
        match save {
            true => save_json(&self.data, MOVED, &*all),
            false => Ok(()),
        }
    }

    /// How many things cleared here are still in the Recycle Bin of this drive,
    /// or only the copies among them.
    pub fn undoable(&self, root: &str, id: &str, copies: bool) -> usize {
        let all = self.moved.lock().unwrap_or_else(|e| e.into_inner());
        things(
            all.iter()
                .filter(|m| m.is_on(root, id) && (m.copy || !copies))
                .filter(|m| m.is_there(root)),
        )
    }

    /// The same for registry entries, which can be put back whatever drive the
    /// window shows.
    pub fn undoable_registry(&self) -> usize {
        let all = self.moved.lock().unwrap_or_else(|e| e.into_inner());
        things(all.iter().filter(|m| m.registry && m.is_there("")))
    }

    /// Puts everything that was cleared on these drives back where it was, and
    /// all registry entries, or only the copies among it. Returns how many things are back, and what
    /// stayed in the Recycle Bin.
    pub fn put_back(
        self: &Arc<Self>,
        roots: &[String],
        copies: bool,
    ) -> Result<(usize, Vec<Left>), String> {
        let turn = self.turn()?;
        let (mut back, mut left) = (Vec::new(), BTreeMap::<_, (usize, Left)>::new());
        let mut touched: Vec<String> = Vec::new();
        // What is done with. Everything else stays on the list, so that nothing
        // is forgotten if this is cut short.
        let mut done = HashSet::new();
        let mut saved = Instant::now();
        let save = |done: &mut HashSet<String>| {
            let done = std::mem::take(done);
            self.keep_moved(|all| all.retain(|m| !done.contains(&m.in_bin)))
        };
        let all = self.moved.lock().unwrap_or_else(|e| e.into_inner()).clone();
        // No drive, for what was in the registry.
        let none = String::new();
        for root in roots.iter().chain((!copies).then_some(&none)) {
            let id = volume::volume(root).map_or(String::new(), |v| v.id);
            let mine = |m: &&Moved| match root.is_empty() {
                true => m.registry,
                false => m.is_on(root, &id) && (m.copy || !copies),
            };
            for m in all.iter().filter(mine) {
                if self.closing.load(Relaxed) {
                    break;
                }
                if !m.registry && !touched.contains(root) {
                    touched.push(root.clone());
                }
                let (in_bin, place) = m.paths(root);
                let result = match m.registry {
                    true => registry::put_back(in_bin.as_ref()),
                    false => recycle::put_back(&in_bin, &place).map(|_| 0),
                };
                match result {
                    Ok(newer) => {
                        done.insert(m.in_bin.clone());
                        back.push(m.clone());
                        if newer > 0 {
                            let why = format!("{newer} registry entries were there again already, and stayed as they are. The backup has the older ones.");
                            let line = (m.title.clone(), why.clone(), in_bin.clone());
                            let (title, path, bytes) = (m.title.clone(), in_bin, 0);
                            left.insert(
                                line,
                                (
                                    1,
                                    Left {
                                        title,
                                        path,
                                        why,
                                        bytes,
                                    },
                                ),
                            );
                        } else if m.registry {
                            let _ = std::fs::remove_file(in_bin);
                        }
                    }
                    Err(why) => {
                        // One line for a cache, however many files it is.
                        let own = if m.copy { place.clone() } else { String::new() };
                        let line = (m.title.clone(), why.clone(), own);
                        let (n, _) = left.entry(line).or_insert_with(|| {
                            let (title, path) = (m.title.clone(), place);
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
                        // If it is still in the bin, it can be tried again.
                        if !m.is_there(root) {
                            done.insert(m.in_bin.clone());
                        }
                    }
                }
                if saved.elapsed().as_millis() > 300 {
                    // Tried again below.
                    let _ = save(&mut done);
                    saved = Instant::now();
                }
            }
        }
        if let Err(why) = save(&mut done) {
            let title = "The list for putting things back".to_string();
            let line = (title.clone(), why.clone(), String::new());
            let (path, bytes) = (String::new(), 0);
            left.insert(
                line,
                (
                    1,
                    Left {
                        title,
                        path,
                        why,
                        bytes,
                    },
                ),
            );
        }
        drop(turn);
        // Where Windows keeps no list of changes, this looks at everything.
        touched.retain(|root| {
            let v = volume::volume(root);
            v.is_some_and(|v| self.drive(&v.id).full.is_some())
        });
        self.scan(&touched, How::Best);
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
    /// many items and bytes each held when the user agreed.
    pub fn empty_bins(&self, seen: &[(String, u64, u64)]) -> Result<(), String> {
        let _turn = self.turn()?;
        let mut problems = Vec::new();
        for v in list_volumes() {
            let Some(&(_, items, bytes)) = seen.iter().find(|s| s.0 == v.root) else {
                continue;
            };
            if recycle::bin(&v.root) != Some((bytes, items)) {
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
            let _ = self.keep_moved(|all| all.retain(|m| !m.is_on(&v.root, &v.id)));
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

/// What could be cleared. Nothing that the user left out, or that holds such a
/// place, since clearing it would take that place along.
pub fn offers(tree: &Tree, root: &str, places: &Places, left_out: &[String]) -> Vec<Candidate> {
    let mut found = clean::find(tree, root, places);
    let holds = |c: &Candidate| left_out.iter().any(|o| within(o, &c.path));
    found.retain(|c| !is_left_out(left_out, &c.path) && !holds(c));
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
                (
                    store.undoable("one", "", false),
                    store.undoable("two", "", false)
                ),
                (1, 1)
            );
        }
        assert!(there.exists());
        std::fs::remove_dir_all(data).unwrap();
    }

    /// A store with its own notes.
    fn own(name: &str) -> (PathBuf, Arc<Store>) {
        let data = std::env::temp_dir().join(format!("disklens-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).unwrap();
        let store = Arc::new(Store::new(data.clone()));
        (data, store)
    }

    #[test]
    fn the_list_follows_a_drive_to_its_new_letter() {
        let (data, store) = own("letter");
        let there = data.join("$Rthere");
        std::fs::write(&there, "x").unwrap();
        let rest = there.to_str().unwrap().split_at(3).1.to_string();
        let root = there.to_str().unwrap()[..3].to_string();
        let item = |letter: &str, volume: &str| Moved {
            drive: letter.into(),
            volume: volume.into(),
            title: letter.into(),
            place: format!("{letter}gone"),
            in_bin: format!("{letter}{rest}"),
            copy: false,
            registry: false,
        };
        // It was Q: when this was moved. Another drive had our letter then.
        let _ = store.keep_moved(|all| all.extend([item("Q:\\", "mine"), item(&root, "other")]));
        assert_eq!(store.undoable(&root, "mine", false), 1);
        assert_eq!(store.undoable(&root, "other", false), 1);
        assert_eq!(store.undoable(&root, "third", false), 0);
        let m = &store.moved.lock().unwrap()[0];
        assert_eq!(m.paths(&root).1, format!("{root}gone"));
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn closing_in_the_middle_forgets_nothing() {
        let (data, store) = own("closing");
        let there = data.join("$Rthere");
        std::fs::write(&there, "x").unwrap();
        let item = |n: u32| {
            let path = there.to_str().unwrap();
            serde_json::json!({ "drive": "one", "title": "t", "place": format!("{n}"), "in_bin": path })
        };
        save_json(&data, MOVED, &[item(1), item(2)]).unwrap();
        drop(store);
        let store = Arc::new(Store::new(data.clone()));
        store.closing.store(true, Relaxed);
        let (back, left) = store.put_back(&["one".into()], false).unwrap();
        assert_eq!((back, left.len()), (0, 0));
        let again = Store::new(data.clone());
        assert_eq!(again.moved.lock().unwrap().len(), 2);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn only_one_thing_is_moved_at_a_time_and_closing_waits_for_it() {
        let (data, store) = own("turns");
        store
            .start_cleaning(1, &[], |store| {
                while !store.progress().stop {
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::thread::sleep(Duration::from_millis(200));
                store.report(|p| p.count = 7);
            })
            .unwrap();
        assert_eq!(store.put_back(&["one".into()], false).err().unwrap(), WAIT);
        assert_eq!(store.empty_bins(&[]).unwrap_err(), WAIT);
        assert!(store.start_cleaning(1, &[], |_| {}).is_err());
        store.close();
        assert_eq!(store.progress().count, 7);
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn a_damaged_history_is_put_aside() {
        let (data, store) = own("history");
        std::fs::write(data.join("history.db"), vec![9; 9000]).unwrap();
        let h = store.history().unwrap();
        h.note("v", 1, 2).unwrap();
        assert_eq!(h.used("v").unwrap(), [(1, 2)]);
        assert_eq!(std::fs::read(data.join("history.bad.db")).unwrap()[0], 9);
        drop(h);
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
            (
                store.undoable("one", "", false),
                store.undoable("one", "", true)
            ),
            (4, 2)
        );
        // Refused, because this is no Recycle Bin: one line for the cache.
        let (back, left) = store.put_back(&["one".into()], false).unwrap();
        assert_eq!((back, left.len()), (0, 4));
        assert!(left
            .iter()
            .any(|l| l.why.starts_with("40 items did not go back.")));
        assert_eq!(store.undoable("one", "", false), 4);
        std::fs::remove_dir_all(data).unwrap();
    }
}
