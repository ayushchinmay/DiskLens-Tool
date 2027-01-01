//! Walks a drive with several workers and builds a [`Tree`]. Needs no admin
//! rights, never follows links, and never reads what is inside files.
//!
//! [`scan`] visits every folder. [`refresh`] brings an earlier result up to
//! date by visiting only the folders that Windows' change log names, and
//! gives the same answer.

use crate::journal::{Journal, Trail};
use crate::tree::{BigFile, Dir, DirId, Linked, Name, Tree};
use crate::tree::{LINK, NO_ACCESS, NO_PARENT, WHOLE};
use crate::win::{self, Handle, ListBuffer, OpenError};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

/// Files at least this big are kept individually.
pub const BIG_FILE: u64 = 1024 * 1024;
/// Files at least this big are asked for their size, not taken from the folder
/// listing. Virtual disks stay open for weeks, and Windows only brings the
/// listing up to date when they are closed.
const HUGE_FILE: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct ScanOptions {
    pub threads: usize,
    /// Count a file with several names once, and use the drive's change log.
    /// Only NTFS gives IDs we can trust.
    pub merge_hard_links: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            threads: default_threads(),
            merge_hard_links: true,
        }
    }
}

/// More than eight workers gains little and makes the PC feel slow.
pub fn default_threads() -> usize {
    std::thread::available_parallelism().map_or(4, |n| (n.get() / 2).clamp(2, 8))
}

/// Shared with the window while a scan runs.
#[derive(Default)]
pub struct Progress {
    pub bytes: AtomicU64,
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub cancel: AtomicBool,
    /// Running totals for the folders at the top of the drive.
    pub top: OnceLock<Vec<(String, AtomicU64)>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    Cancelled,
    /// The starting folder could not be opened.
    CannotOpen,
    /// The drive went away part-way, so the numbers would be wrong.
    DriveGone,
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(match self {
            ScanError::Cancelled => "The scan was stopped.",
            ScanError::CannotOpen => "Windows would not open this drive or folder.",
            ScanError::DriveGone => "The drive was disconnected during the scan.",
        })
    }
}
impl std::error::Error for ScanError {}

/// Why a quick refresh could not be done. A full scan is needed instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefreshError {
    /// This kind of drive keeps no change log.
    NoLog,
    /// The log no longer reaches back to the last scan.
    LogTooShort,
    /// A folder is still there, but was nowhere to be found.
    Astray,
    /// The scan itself failed or was stopped.
    Scan(ScanError),
}

impl From<ScanError> for RefreshError {
    fn from(e: ScanError) -> Self {
        RefreshError::Scan(e)
    }
}

impl std::fmt::Display for RefreshError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            RefreshError::NoLog => f.write_str("This drive keeps no change log."),
            RefreshError::LogTooShort => {
                f.write_str("Windows' change log no longer reaches back to the last scan.")
            }
            RefreshError::Astray => f.write_str("Some folders look different from before."),
            RefreshError::Scan(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for RefreshError {}

enum Start {
    Root,
    /// The parent is kept open until every child has been opened.
    Child(Vec<u16>, Arc<Handle>),
    /// A folder from the last scan, wherever it is now.
    Known,
    /// Not a folder: a file whose names changed. Finds the folders holding it.
    NamesOf(u64),
}

struct Job {
    id: DirId,
    start: Start,
    top: u32,
    /// Read everything below, whether or not the last scan had it.
    afresh: bool,
}

impl Job {
    fn new(id: DirId, start: Start) -> Job {
        Job {
            id,
            start,
            top: NO_TOP,
            afresh: false,
        }
    }
}

/// Folders from the last scan by ID.
///
/// An ID can belong to several: a folder moved during a scan is seen twice,
/// and a Store app's private copy of AppData has the IDs of the real one.
#[derive(Default)]
struct Known {
    one: HashMap<u64, DirId>,
    /// Every folder with an ID that is not theirs alone.
    several: HashMap<u64, Vec<DirId>>,
    /// Which have been found in this refresh.
    found: Vec<AtomicBool>,
}

impl Known {
    fn of(old: &Tree) -> Known {
        let mut k = Known::default();
        for (i, d) in (1..).zip(&old.dirs[1..]) {
            if d.flags & LINK == 0 && d.file_id != 0 {
                if let Some(other) = k.one.insert(d.file_id, i) {
                    k.several
                        .entry(d.file_id)
                        .or_insert_with(|| vec![other])
                        .push(i);
                }
            }
        }
        k.found = old.dirs.iter().map(|_| AtomicBool::new(false)).collect();
        k
    }

    fn all(&self, id: u64) -> impl Iterator<Item = DirId> + '_ {
        let several = self.several.get(&id);
        let one = self.one.get(&id).filter(|_| several.is_none());
        several.into_iter().flatten().chain(one).copied()
    }

    /// Which one is this, listed in `parent` with this name? Each is given
    /// out once. `Err` means it is new, and whether to doubt what is below it.
    fn claim(&self, old: &Tree, id: u64, parent: DirId, name: &[u16]) -> Result<DirId, bool> {
        let &one = self.one.get(&id).ok_or(false)?;
        let which = match self.several.get(&id) {
            None => Some(one),
            Some(all) => all.iter().copied().find(|&i| {
                let d = &old.dirs[i as usize];
                d.parent == parent && old.name(d.name) == name
            }),
        };
        which
            .filter(|&i| !self.found[i as usize].swap(true, Relaxed))
            .ok_or(true)
    }
}

#[derive(Default)]
struct Queue {
    jobs: Vec<Job>,
    /// Jobs waiting plus jobs being worked on.
    pending: usize,
}

struct Shared<'a> {
    queue: Mutex<Queue>,
    wake: Condvar,
    next_id: AtomicU32,
    progress: &'a Progress,
    options: &'a ScanOptions,
    root: &'a [u16],
    log: Option<&'a Journal>,
    trail: Option<&'a Trail>,
    /// The last scan, in a refresh.
    old: Option<&'a Tree>,
    /// Empty in a full scan.
    known: Known,
    /// Which folders from the last scan are being reread.
    reread: Vec<AtomicBool>,
}

/// What one worker found, merged once all workers finish.
#[derive(Default)]
struct Found {
    names: Vec<u16>,
    dirs: Vec<(DirId, Dir)>,
    totals: Vec<(DirId, Totals)>,
    files: Vec<BigFile>,
    /// File ID, folder, size: used to spot one file under several names.
    ids: Vec<(u64, DirId, u64)>,
    /// Folders from the last scan: where each was found this time.
    placed: Vec<(DirId, DirId, Name)>,
}

#[derive(Default, Clone, Copy)]
pub(crate) struct Totals {
    pub bytes: u64,
    pub waste: u64,
    pub files: u32,
    pub newest: i64,
    flags: u8,
}

impl Found {
    fn add_name(&mut self, n: &[u16]) -> Name {
        let start = self.names.len() as u32;
        self.names.extend_from_slice(n);
        Name {
            start,
            len: n.len() as u16,
        }
    }
}

const NO_TOP: u32 = u32::MAX;

/// Scans everything under `root`, for example `C:\`.
pub fn scan(root: &str, options: &ScanOptions, progress: &Progress) -> Result<Tree, ScanError> {
    // Whatever changes from here on is for the next refresh to catch.
    let log = options
        .merge_hard_links
        .then(|| Journal::open(root))
        .flatten();
    let trail = log.as_ref().map(Trail::start);
    let root = win::wide(root);
    let mut tree = run(
        Shared {
            queue: Mutex::default(),
            wake: Condvar::new(),
            next_id: AtomicU32::new(1),
            progress,
            options,
            root: &root,
            log: log.as_ref(),
            trail: trail.as_ref(),
            old: None,
            known: Known::default(),
            reread: Vec::new(),
        },
        vec![Job::new(0, Start::Root)],
    )
    .map_err(|e| match e {
        RefreshError::Scan(e) => e,
        _ => ScanError::CannotOpen,
    })?;
    tree.trail = trail;
    Ok(tree)
}

/// Brings an earlier scan up to date by rereading only what changed since.
/// `trail` is the one that came with `old`, or a later state of it.
pub fn refresh(
    old: &Tree,
    trail: &Trail,
    options: &ScanOptions,
    progress: &Progress,
) -> Result<Tree, RefreshError> {
    let log = Journal::open(&String::from_utf16_lossy(&old.root)).ok_or(RefreshError::NoLog)?;
    let mut trail = trail.clone();
    trail.follow(&log).map_err(|_| RefreshError::LogTooShort)?;

    let known = Known::of(old);
    let reread: Vec<AtomicBool> = old.dirs.iter().map(|_| AtomicBool::new(false)).collect();
    let changed = trail
        .folders
        .iter()
        .chain(trail.open.values().map(|o| &o.0));
    let mut jobs = vec![Job::new(0, Start::Root)];
    reread[0].store(true, Relaxed);
    let huge = old.files.iter().filter(|f| f.bytes >= HUGE_FILE);
    for id in changed
        .flat_map(|&id| known.all(id))
        .chain(huge.map(|f| f.parent))
    {
        if !reread[id as usize].swap(true, Relaxed) {
            jobs.push(Job::new(id, Start::Known));
        }
    }
    let linked = trail.linked.iter();
    jobs.extend(linked.map(|&file| Job::new(0, Start::NamesOf(file))));
    let mut tree = run(
        Shared {
            queue: Mutex::default(),
            wake: Condvar::new(),
            next_id: AtomicU32::new(old.dirs.len() as u32),
            progress,
            options,
            root: &old.root,
            log: Some(&log),
            trail: Some(&trail),
            old: Some(old),
            known,
            reread,
        },
        jobs,
    )?;
    trail.settle();
    tree.trail = Some(trail);
    Ok(tree)
}

fn run(mut shared: Shared, jobs: Vec<Job>) -> Result<Tree, RefreshError> {
    drop(win::open_dir(shared.root).map_err(|_| ScanError::CannotOpen)?);
    shared.queue = Mutex::new(Queue {
        pending: jobs.len(),
        jobs,
    });
    let found: Vec<Found> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..shared.options.threads.max(1))
            .map(|_| s.spawn(|| work(&shared)))
            .collect();
        workers
            .into_iter()
            .map(|w| w.join().expect("scan worker panicked"))
            .collect()
    });
    if shared.progress.cancel.load(Relaxed) {
        return Err(ScanError::Cancelled.into());
    }
    if win::open_dir(shared.root).is_err() {
        return Err(ScanError::DriveGone.into());
    }
    let reread: Vec<bool> = shared.reread.iter().map(|r| r.load(Relaxed)).collect();
    if astray(&shared, &reread) {
        return Err(RefreshError::Astray);
    }
    Ok(merge(
        shared.root.to_vec(),
        shared.next_id.load(Relaxed) as usize,
        shared.old.map(|t| (t, reread.as_slice())),
        found,
        shared.options.merge_hard_links,
        |file| {
            let h = win::open_id(&shared.log?.drive, file, false).ok()?;
            match win::file_size(&h, false)? {
                // Shrunken, or moved into the folder's own record.
                (0, _) => win::file_size(&h, true).map(|s| s.0),
                (bytes, _) => Some(bytes),
            }
        },
    ))
}

/// Whether a refresh lost sight of a folder that is still in its old place.
/// To a program from the Microsoft Store, Windows passes another folder off as
/// AppData, so a scan made by any other program does not fit what it sees.
fn astray(shared: &Shared, reread: &[bool]) -> bool {
    const WORTH_CHECKING: u64 = 10 * 1024 * 1024;
    let (Some(old), Some(log)) = (shared.old, shared.log) else {
        return false;
    };
    old.dirs.iter().enumerate().skip(1).any(|(i, d)| {
        reread[d.parent as usize]
            && d.flags & LINK == 0
            && d.total_bytes >= WORTH_CHECKING
            && !shared.known.found[i].load(Relaxed)
            && win::open_id(&log.drive, d.file_id, true).is_ok()
            && win::open_dir(&old.path(i as DirId)).is_ok()
    })
}

fn work(shared: &Shared) -> Found {
    win::lower_priority();
    let mut found = Found::default();
    let mut buf = ListBuffer::default();
    loop {
        let job = {
            let mut q = shared.queue.lock().unwrap();
            loop {
                if shared.progress.cancel.load(Relaxed) || q.pending == 0 {
                    shared.wake.notify_all();
                    return found;
                }
                // Newest first: finishes one branch before starting another,
                // so few folders are held open at once.
                if let Some(j) = q.jobs.pop() {
                    break j;
                }
                q = shared.wake.wait(q).unwrap();
            }
        };
        let children = visit(shared, job, &mut found, &mut buf);
        let mut q = shared.queue.lock().unwrap();
        q.pending += children.len();
        q.pending -= 1;
        let (more, done) = (children.len() > 1, q.pending == 0);
        q.jobs.extend(children);
        drop(q);
        if more || done {
            shared.wake.notify_all();
        }
    }
}

fn visit(shared: &Shared, job: Job, found: &mut Found, buf: &mut ListBuffer) -> Vec<Job> {
    let progress = shared.progress;
    let is_root = matches!(job.start, Start::Root);
    let opened = match &job.start {
        Start::Root => win::open_dir(shared.root),
        Start::Child(name, parent) => win::open_child(parent, name),
        Start::Known => open_known(shared, job.id),
        Start::NamesOf(file) => return folders_to_reread(shared, *file),
    };
    // Releases the parent as soon as its last child is open.
    drop(job.start);
    // An administrator's scan saw what is in here, and that is better than
    // nothing.
    let known = shared
        .old
        .filter(|t| t.dirs[0].flags & WHOLE != 0 && (job.id as usize) < t.dirs.len());
    if let (Some(_), Err(OpenError::Denied)) = (known, &opened) {
        shared.reread[job.id as usize].store(false, Relaxed);
        return Vec::new();
    }

    let mut totals = Totals::default();
    let mut children = Vec::new();
    let mut top_names = Vec::new();
    let result = opened.and_then(|handle| {
        let folder = Arc::new(handle);
        win::list(&folder, buf, |e| {
            if e.is_dir() {
                let link = e.is_link();
                let name = found.add_name(e.name);
                let mut afresh = job.afresh;
                if let (false, false, Some(old)) = (link, afresh, shared.old) {
                    match shared.known.claim(old, e.file_id, job.id, e.name) {
                        Ok(id) => return found.placed.push((id, job.id, name)),
                        Err(doubt) => afresh = doubt,
                    }
                }
                let id = shared.next_id.fetch_add(1, Relaxed);
                let flags = if link { LINK } else { 0 };
                found.dirs.push((
                    id,
                    Dir {
                        name,
                        parent: job.id,
                        flags,
                        file_id: e.file_id,
                        ..Dir::default()
                    },
                ));
                if !link {
                    let top = if is_root {
                        top_names.push((String::from_utf16_lossy(e.name), AtomicU64::new(0)));
                        top_names.len() as u32 - 1
                    } else {
                        job.top
                    };
                    children.push(Job {
                        id,
                        start: Start::Child(e.name.to_vec(), folder.clone()),
                        top,
                        afresh,
                    });
                }
                return;
            }
            let writing = shared
                .trail
                .is_some_and(|t| t.open.contains_key(&e.file_id));
            let (bytes, length) = size_on_disk(&e, &folder, writing);
            totals.bytes += bytes;
            totals.waste += bytes.saturating_sub(length);
            totals.files += 1;
            totals.newest = totals.newest.max(e.modified);
            if bytes >= BIG_FILE {
                let name = found.add_name(e.name);
                found.files.push(BigFile {
                    id: e.file_id,
                    name,
                    parent: job.id,
                    bytes,
                    modified: e.modified,
                    created: e.created,
                });
            }
            if shared.options.merge_hard_links && bytes > 0 {
                found.ids.push((e.file_id, job.id, bytes));
            }
        })
    });
    match result {
        // Deleted while we were scanning: simply not there any more.
        Ok(()) | Err(OpenError::Gone) => {}
        Err(OpenError::Denied | OpenError::Other(_)) => totals.flags = NO_ACCESS,
    }
    if is_root {
        let _ = progress.top.set(top_names);
    } else if let Some((_, b)) = progress.top.get().and_then(|t| t.get(job.top as usize)) {
        b.fetch_add(totals.bytes, Relaxed);
    }
    progress.bytes.fetch_add(totals.bytes, Relaxed);
    progress.files.fetch_add(totals.files as u64, Relaxed);
    progress.dirs.fetch_add(1, Relaxed);
    found.totals.push((job.id, totals));
    children
}

/// Opens a folder from the last scan. Its ID says for certain which one it is,
/// but its old path is tried first: to a program from the Microsoft Store,
/// Windows shows a mix of two places in AppData, and opening that by ID gives
/// only one of them.
fn open_known(shared: &Shared, id: DirId) -> Result<Handle, OpenError> {
    let (Some(old), Some(log)) = (shared.old, shared.log) else {
        return Err(OpenError::Gone);
    };
    let file_id = old.dirs[id as usize].file_id;
    match win::open_dir(&old.path(id)) {
        Ok(h) if win::id_of(&h) == Some(file_id) => Ok(h),
        _ => win::open_id(&log.drive, file_id, true),
    }
}

/// Known folders that hold a name of this file and aren't being reread yet.
fn folders_to_reread(shared: &Shared, file: u64) -> Vec<Job> {
    let Some(log) = shared.log else {
        return Vec::new();
    };
    // If the file is gone, so are its names, and each was logged by itself.
    let folders = win::open_id(&log.drive, file, false)
        .ok()
        .and_then(|h| win::folders_of(&h))
        .unwrap_or_default();
    let mut jobs = Vec::new();
    for folder in folders {
        for id in shared.known.all(folder) {
            if !shared.reread[id as usize].swap(true, Relaxed) {
                jobs.push(Job::new(id, Start::Known));
            }
        }
    }
    jobs
}

/// Space used, and the length of the contents.
fn size_on_disk(e: &win::RawEntry, folder: &Handle, writing: bool) -> (u64, u64) {
    // Asking about a link would answer for what it points to.
    if e.is_link() {
        return (e.allocated, e.length);
    }
    let shrunken = e.needs_exact_size();
    if shrunken || writing || e.allocated >= HUGE_FILE {
        if let Some((bytes, length)) = win::child_size(folder, e.name, shrunken) {
            return (bytes, length.unwrap_or(e.length));
        }
    }
    (e.allocated, e.length)
}

/// Puts together what the workers found and, in a refresh, everything from
/// the last scan that did not need rereading.
fn merge(
    root: Vec<u16>,
    count: usize,
    old: Option<(&Tree, &[bool])>,
    found: Vec<Found>,
    merge_links: bool,
    ask: impl Fn(u64) -> Option<u64>,
) -> Tree {
    let (mut dirs, mut names, mut files, mut ids) = match old {
        Some((tree, reread)) => carry_over(tree, reread),
        None => Default::default(),
    };
    dirs.resize(count, Dir::default());
    dirs[0].parent = NO_PARENT;
    names.reserve(found.iter().map(|f| f.names.len()).sum());
    files.reserve(found.iter().map(|f| f.files.len()).sum());
    ids.reserve(found.iter().map(|f| f.ids.len()).sum());
    let mut all_totals = Vec::new();
    for f in found {
        let base = names.len() as u32;
        names.extend_from_slice(&f.names);
        for (id, mut d) in f.dirs {
            d.name.start += base;
            dirs[id as usize] = d;
        }
        for (id, parent, mut name) in f.placed {
            name.start += base;
            let d = &mut dirs[id as usize];
            (d.parent, d.name) = (parent, name);
        }
        for mut b in f.files {
            b.name.start += base;
            files.push(b);
        }
        all_totals.extend(f.totals);
        ids.extend(f.ids);
    }
    for (id, t) in all_totals {
        let d = &mut dirs[id as usize];
        d.own_bytes = t.bytes;
        d.own_waste = t.waste;
        d.own_files = t.files;
        d.own_newest = t.newest;
        d.flags |= t.flags;
    }
    if old.is_some() {
        (dirs, names) = renumber(&dirs, &names, &mut files, &mut ids);
    }
    let linked = if merge_links {
        count_once(&mut dirs, &names, &mut files, ids, ask)
    } else {
        Linked::default()
    };
    Tree::new(root, dirs, files, names, linked)
}

type Parts = (Vec<Dir>, Vec<u16>, Vec<BigFile>, Vec<(u64, DirId, u64)>);

/// The last scan without what was reread. Folders listed in a reread folder
/// are cut loose: they belong wherever they were found this time, if anywhere.
fn carry_over(old: &Tree, reread: &[bool]) -> Parts {
    let mut dirs = old.dirs.clone();
    for (i, d) in dirs.iter_mut().enumerate() {
        if i > 0 && reread[d.parent as usize] {
            d.parent = NO_PARENT;
        }
        if reread[i] {
            d.flags &= !NO_ACCESS;
            d.own_bytes = 0;
        } else {
            // As listed. Which name of a file counts is worked out again.
            d.own_bytes += d.shared_bytes;
        }
        d.shared_bytes = 0;
    }
    let kept = |parent: DirId| !reread[parent as usize];
    (
        dirs,
        old.names.clone(),
        old.files
            .iter()
            .chain(&old.linked.files)
            .filter(|f| kept(f.parent))
            .cloned()
            .collect(),
        old.linked
            .names
            .iter()
            .filter(|n| kept(n.1))
            .copied()
            .collect(),
    )
}

/// Leaves out folders that can no longer be reached from the root, and puts
/// every parent before its children again.
pub(crate) fn renumber(
    dirs: &[Dir],
    names: &[u16],
    files: &mut Vec<BigFile>,
    ids: &mut Vec<(u64, DirId, u64)>,
) -> (Vec<Dir>, Vec<u16>) {
    let mut next = vec![NO_PARENT; dirs.len()];
    let mut first = vec![NO_PARENT; dirs.len()];
    for (i, d) in dirs.iter().enumerate().skip(1).rev() {
        if d.parent != NO_PARENT {
            next[i] = std::mem::replace(&mut first[d.parent as usize], i as u32);
        }
    }
    let mut new_names = Vec::with_capacity(names.len());
    let mut rename = |n: Name| {
        let start = new_names.len() as u32;
        new_names.extend_from_slice(&names[n.start as usize..][..n.len as usize]);
        Name { start, len: n.len }
    };
    let mut order: Vec<DirId> = vec![0];
    let mut now = vec![NO_PARENT; dirs.len()];
    let mut out = Vec::with_capacity(dirs.len());
    let mut at = 0;
    while let Some(&id) = order.get(at) {
        let d = &dirs[id as usize];
        now[id as usize] = at as u32;
        out.push(Dir {
            name: rename(d.name),
            parent: match d.parent {
                NO_PARENT => NO_PARENT,
                p => now[p as usize],
            },
            ..d.clone()
        });
        let mut child = first[id as usize];
        while child != NO_PARENT {
            order.push(child);
            child = next[child as usize];
        }
        at += 1;
    }
    files.retain_mut(|f| {
        f.parent = now[f.parent as usize];
        if f.parent != NO_PARENT {
            f.name = rename(f.name);
        }
        f.parent != NO_PARENT
    });
    ids.retain_mut(|n| {
        n.1 = now[n.1 as usize];
        n.1 != NO_PARENT
    });
    (out, new_names)
}

/// A file with several names takes up space once. Keep it in one folder, and
/// always the same one, so totals don't jump about between scans.
///
/// When such a file changes, Windows only brings one of its names up to date.
/// If they disagree, `ask` settles it.
pub(crate) fn count_once(
    dirs: &mut [Dir],
    names: &[u16],
    files: &mut Vec<BigFile>,
    mut ids: Vec<(u64, DirId, u64)>,
    ask: impl Fn(u64) -> Option<u64>,
) -> Linked {
    let mut linked = Linked::default();
    ids.sort_unstable();
    let mut owners: HashMap<u64, DirId> = HashMap::new();
    let mut keys: HashMap<DirId, (bool, Vec<u16>)> = HashMap::new();
    let mut right: HashMap<u64, u64> = HashMap::new();
    let mut from = 0;
    while from < ids.len() {
        let mut to = from + 1;
        while to < ids.len() && ids[to].0 == ids[from].0 {
            to += 1;
        }
        if to - from > 1 {
            let same = &mut ids[from..to];
            if same.iter().any(|n| n.2 != same[0].2) {
                let most = same.iter().map(|n| n.2).max().unwrap();
                let bytes = ask(same[0].0).unwrap_or(most);
                right.insert(same[0].0, bytes);
                for n in same.iter_mut() {
                    let own = &mut dirs[n.1 as usize].own_bytes;
                    *own = own.saturating_sub(n.2) + bytes;
                    n.2 = bytes;
                }
            }
            let same = &*same;
            linked.names.extend_from_slice(same);
            for &(_, d, _) in same {
                keys.entry(d).or_insert_with(|| sort_key(dirs, names, d));
            }
            let owner = same.iter().map(|x| x.1).min_by_key(|d| &keys[d]).unwrap();
            owners.insert(same[0].0, owner);
            let mut kept = false;
            for &(_, d, bytes) in same {
                if d == owner && !kept {
                    kept = true;
                    continue;
                }
                let dir = &mut dirs[d as usize];
                dir.own_bytes = dir.own_bytes.saturating_sub(bytes);
                dir.shared_bytes += bytes;
            }
        }
        from = to;
    }
    let mut seen = HashSet::new();
    files.retain_mut(|f| {
        // Each name can carry a size from another day.
        f.bytes = right.get(&f.id).copied().unwrap_or(f.bytes);
        let counts = match owners.get(&f.id) {
            Some(&owner) => f.parent == owner && seen.insert(f.id),
            None => true,
        };
        if !counts {
            linked.files.push(f.clone());
        }
        counts
    });
    linked
}

/// Which folder a file with several names counts in.
pub(crate) fn counts_in(dirs: &[Dir], names: &[u16], same: &[(u64, DirId, u64)]) -> DirId {
    let all = same.iter().map(|n| n.1);
    all.min_by_key(|&d| sort_key(dirs, names, d)).unwrap()
}

/// Windows keeps a store of its own files in WinSxS and links them out to
/// where they are used, so the place of use is the more helpful owner.
fn sort_key(dirs: &[Dir], names: &[u16], id: DirId) -> (bool, Vec<u16>) {
    let store = win::wide("WinSxS");
    let mut in_store = false;
    let mut parts = Vec::new();
    let mut at = id;
    while at != 0 {
        let d = &dirs[at as usize];
        let n = &names[d.name.start as usize..d.name.start as usize + d.name.len as usize];
        in_store |= n == store;
        parts.push(n);
        at = d.parent;
    }
    (
        in_store,
        parts
            .into_iter()
            .rev()
            .collect::<Vec<_>>()
            .join(&(b'\\' as u16)),
    )
}

/// One item in a live folder listing.
#[derive(Debug, Clone)]
pub struct Entry {
    pub name: String,
    pub is_dir: bool,
    pub is_link: bool,
    /// Size on disk. Zero for folders; ask the tree for those.
    pub bytes: u64,
    pub modified: i64,
    pub created: i64,
    pub file_id: u64,
}

/// Reads one folder straight from disk.
pub fn list_folder(path: &[u16]) -> Result<Vec<Entry>, OpenError> {
    let handle = win::open_dir(path)?;
    let mut out = Vec::new();
    win::list(&handle, &mut ListBuffer::default(), |e| {
        out.push(Entry {
            name: String::from_utf16_lossy(e.name),
            is_dir: e.is_dir(),
            is_link: e.is_link(),
            bytes: if e.is_dir() {
                0
            } else {
                size_on_disk(&e, &handle, false).0
            },
            modified: e.modified,
            created: e.created,
            file_id: e.file_id,
        });
    })?;
    Ok(out)
}
