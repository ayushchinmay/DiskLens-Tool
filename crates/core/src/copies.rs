//! Finds files that hold exactly the same, and clears the ones the user picks.
//!
//! [`find`] goes from cheap to thorough: first the length, as the folder lists
//! it, then the first and last part of the contents, and only when those match
//! every byte. A file with several names is one file and never a copy of
//! itself. One that is only online is left out, and never downloaded.
//!
//! [`Twins::clear`] trusts none of that by the time something moves. It keeps
//! hold of one file that stays, so that it can't go away meanwhile, and makes
//! sure that both are still what was compared.

use crate::clean::{join, lookup, path_now, straight};
use crate::kinds::{ending, kind, MODELS};
use crate::places::{within, Places};
use crate::recycle::{Kept, Recycler};
use crate::tree::{Dir, DirId, Tree, LINK};
use crate::win::{self, Looked, OpenError};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::Cryptography::*;
use windows_sys::Win32::Storage::FileSystem::*;

/// What is read from both ends before reading a whole file.
const PART: u64 = 64 * 1024;
/// How much to read at once. Between two of these a check can be stopped.
const CHUNK: usize = 1024 * 1024;
const SHARE_ALL: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;

// ---- where to look ----

/// A folder with files that could have a copy somewhere.
#[derive(Clone, Debug)]
pub struct Folder {
    pub path: String,
    /// Folders on the same physical disk are read one after another.
    pub disk: u32,
    pub names: Vec<String>,
    /// Part of someone's project, which may not work without its files.
    pub project: bool,
}

/// Folders of these names belong to Windows, to apps or to tools, wherever
/// they are. What is in them only looks spare.
const NOT_YOURS: &[&str] = &[
    "appdata",
    "epic games",
    "node_modules",
    "program files",
    "program files (x86)",
    "programdata",
    "recovery",
    "site-packages",
    "steamapps",
    "system volume information",
    "windows.old",
    "windowsapps",
    "xboxgames",
];
/// Parts of programs. A folder with one of these in it is a program's own.
const LIBRARIES: &[&str] = &[
    "dll", "dylib", "mui", "node", "ocx", "pyd", "rlib", "rmeta", "so", "sys", "winmd",
];
/// Except for these, where anything can end up.
const MIXED: &[&str] = &[
    "desktop",
    "documents",
    "downloads",
    "music",
    "pictures",
    "videos",
];

/// A folder that holds one of these is a project, with all that is below it.
/// Not what editors leave behind, as they do that in any folder. And not the
/// [`MIXED`] ones, a home folder or a whole drive, which hold much else.
const PROJECT: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".venv",
    "__pycache__",
    "node_modules",
    "python_embeded", // spelled like this by ComfyUI
    "venv",
];

/// Where the user's own big files are on a scanned drive. Leaves out Windows,
/// the Recycle Bin, and everything that belongs to an app, which needs its own
/// copy. `root` is the drive's letter now, and `programs` are folders that
/// apps were installed in.
pub fn folders(
    tree: &Tree,
    root: &str,
    disk: u32,
    places: &Places,
    programs: &[&str],
) -> Vec<Folder> {
    let known = [&places.windows, &places.program_data, &places.local]
        .into_iter()
        .chain([&places.roaming])
        .chain(&places.programs)
        .map(String::as_str)
        .chain(programs.iter().copied());
    let apps: HashSet<DirId> = known.filter_map(|p| lookup(tree, root, p)).collect();
    let home = lookup(tree, root, &places.home);
    let library = |name: &str| LIBRARIES.contains(&ending(name).as_str());
    let low = |d: &Dir| tree.name_text(d.name).to_lowercase();
    let signs = tree.dirs.iter();
    let signs = signs.filter(|d| PROJECT.contains(&low(d).as_str()));
    let marked: HashSet<DirId> = signs.map(|d| d.parent).collect();

    let mut out = Vec::new();
    let mut skip: Vec<bool> = Vec::with_capacity(tree.dirs.len());
    let mut project: Vec<bool> = Vec::with_capacity(tree.dirs.len());
    // A parent always comes before its children.
    for (id, d) in (0 as DirId..).zip(&tree.dirs) {
        let above = skip.get(d.parent as usize).copied().unwrap_or(false);
        let name = low(d);
        let mixed = id == 0 || Some(id) == home || MIXED.contains(&name.as_str());
        let inside = project.get(d.parent as usize).copied().unwrap_or(false);
        project.push(inside || (!mixed && marked.contains(&id)));
        let mut theirs = above
            || d.flags & LINK != 0
            || name.starts_with(['.', '$'])
            || NOT_YOURS.contains(&name.as_str())
            || apps.contains(&id);
        if !theirs {
            let files = tree.child_files(id).iter();
            let mut names: Vec<String> = files
                .map(|&f| tree.name_text(tree.files[f as usize].name))
                .collect();
            let all = names.len();
            names.retain(|n| !library(n));
            theirs = names.len() < all && !mixed;
            if !theirs && !names.is_empty() {
                let path = path_now(tree, id, root);
                out.push(Folder {
                    path,
                    disk,
                    names,
                    project: project[id as usize],
                });
            }
        }
        skip.push(theirs);
    }
    out
}

// ---- looking ----

type Hash = [u8; 32];

/// What tells whether a file is still the one that was looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    volume: u32,
    id: u64,
    length: u64,
    modified: i64,
    /// Zero where the drive keeps no change log, as in [`Looked::logged`].
    logged: i64,
}

impl Stamp {
    fn of(l: &Looked) -> Stamp {
        Stamp {
            volume: l.volume,
            id: l.id,
            length: l.length,
            modified: l.modified,
            logged: l.logged,
        }
    }
    fn same_file(&self, other: &Stamp) -> bool {
        (self.volume, self.id) == (other.volume, other.id)
    }
}

/// One of several files with the same contents.
#[derive(Clone, Debug)]
pub struct Twin {
    pub path: String,
    /// Space it uses, which is less than its length if it is compressed.
    pub bytes: u64,
    pub modified: i64,
    /// When it appeared in this place.
    pub created: i64,
    /// An app or a project may count on finding it in this place. A guess, from
    /// what it is and where it is.
    pub needed: bool,
    /// Turned out to hold something else by now, so it is no longer one of them.
    pub differs: bool,
    stamp: Stamp,
}

/// Files that hold exactly the same, the one that was there first on top.
#[derive(Clone, Debug)]
pub struct Twins {
    pub length: u64,
    pub files: Vec<Twin>,
    hash: Hash,
}

/// How a check is going. Shared with the window while it runs.
#[derive(Default)]
pub struct Check {
    pub stop: AtomicBool,
    /// 1 lists folders, 2 reads the ends of files, 3 reads whole files.
    pub step: AtomicU8,
    /// Out of `total`: folders, files or bytes, depending on the step.
    pub done: AtomicU64,
    pub total: AtomicU64,
    /// Files that could not be compared, mostly because something uses them.
    pub unread: AtomicU64,
    /// What is certain so far.
    pub found: Mutex<Vec<Twins>>,
}

impl Check {
    fn begin(&self, step: u8, total: u64) {
        self.done.store(0, Relaxed);
        self.total.store(total, Relaxed);
        self.step.store(step, Relaxed);
    }
    fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }
}

/// A file while it is being looked into.
struct Maybe {
    path: String,
    disk: u32,
    bytes: u64,
    created: i64,
    length: u64,
    needed: bool,
    /// Once its ends have been read.
    ends: Mutex<Option<(Stamp, Hash)>>,
}

/// Fills [`Check::found`], the files worth most first, leaving out any shorter
/// than `least`. Reads at the lowest priority Windows has, one file at a time
/// per disk, so that whatever else the PC is doing goes first.
///
/// With `near`, such as `E:\`, only files there and whatever could be a copy of
/// one of them are read. The rest is dropped as soon as its length is known.
pub fn find(folders: &[Folder], least: u64, near: &str, check: &Check) {
    let asked = |path: &str| near.is_empty() || within(path, near);
    check.begin(1, folders.len() as u64);
    let listed = Mutex::new(Vec::new());
    each(
        folders,
        |f| f.disk,
        check,
        |f, _| {
            let mine = list(f, least);
            listed.lock().unwrap().extend(mine);
            check.done.fetch_add(1, Relaxed);
        },
    );

    let mut same: HashMap<u64, Vec<Maybe>> = HashMap::new();
    for m in listed.into_inner().unwrap() {
        same.entry(m.length).or_default().push(m);
    }
    same.retain(|_, all| all.len() > 1 && all.iter().any(|m| asked(&m.path)));
    let mut all: Vec<Maybe> = same.into_values().flatten().collect();
    // Neighbours on the drive one after another.
    all.sort_by(|a, b| a.path.cmp(&b.path));
    check.begin(2, all.len() as u64);
    each(
        &all,
        |m| m.disk,
        check,
        |m, buf| {
            match ends(m, buf) {
                Ok(seen) => *m.ends.lock().unwrap() = seen,
                Err(Unread) => _ = check.unread.fetch_add(1, Relaxed),
            }
            check.done.fetch_add(1, Relaxed);
        },
    );
    if check.stopped() {
        return;
    }

    let mut alike: HashMap<(u64, Hash), Vec<Twin>> = HashMap::new();
    let (mut disks, mut ids) = (HashMap::new(), HashSet::new());
    for m in all {
        let Some((stamp, ends)) = m.ends.into_inner().unwrap() else {
            continue;
        };
        // One file reached along two ways is still one file.
        if ids.insert((stamp.volume, stamp.id)) {
            disks.insert(m.path.clone(), m.disk);
            alike.entry((m.length, ends)).or_default().push(Twin {
                path: m.path,
                bytes: m.bytes,
                modified: stamp.modified,
                created: m.created,
                needed: m.needed,
                differs: false,
                stamp,
            });
        }
    }
    let mut alike: Vec<Group> = alike
        .into_iter()
        .filter(|(_, files)| files.len() > 1 && files.iter().any(|f| asked(&f.path)))
        .map(|((length, _), files)| Group {
            length,
            read: Mutex::new((0, vec![None; files.len()])),
            files,
        })
        .collect();
    // So that stopping early still leaves the ones worth most.
    alike.sort_by_key(|g| std::cmp::Reverse(g.length * (g.files.len() as u64 - 1)));
    let jobs: Vec<(&Group, usize)> = alike
        .iter()
        .flat_map(|g| (0..g.files.len()).map(move |n| (g, n)))
        .collect();
    check.begin(3, jobs.iter().map(|(g, _)| g.length).sum());
    each(
        &jobs,
        |(g, n)| disks[&g.files[*n].path],
        check,
        |&(g, n), buf| {
            let read = Cell::new(0);
            let on_read = |more| {
                read.set(read.get() + more);
                check.done.fetch_add(more, Relaxed);
            };
            let hash = whole(&g.files[n], buf, &|| check.stopped(), &on_read);
            if check.stopped() {
                return;
            }
            if hash.is_none() {
                check.unread.fetch_add(1, Relaxed);
                check.done.fetch_add(g.length - read.get(), Relaxed);
            }
            let sure = g.add(n, hash);
            if !sure.is_empty() {
                let mut found = check.found.lock().unwrap();
                found.extend(sure);
                found.sort_by_key(|t| std::cmp::Reverse(t.extra()));
            }
        },
    );
}

/// Runs `work` for every job, with one quiet reader per disk.
fn each<T: Sync>(
    jobs: &[T],
    disk: impl Fn(&T) -> u32,
    check: &Check,
    work: impl Fn(&T, &mut [u8]) + Sync,
) {
    let mut by_disk: BTreeMap<u32, Vec<&T>> = BTreeMap::new();
    for j in jobs {
        by_disk.entry(disk(j)).or_default().push(j);
    }
    let work = &work;
    std::thread::scope(|s| {
        for mine in by_disk.into_values() {
            s.spawn(move || {
                win::stay_in_background();
                let mut buf = vec![0; CHUNK];
                for j in mine {
                    if check.stopped() {
                        return;
                    }
                    work(j, &mut buf);
                }
            });
        }
    });
}

/// Files with the same length and the same ends.
struct Group {
    length: u64,
    files: Vec<Twin>,
    /// How many were read in full, and what came out for each.
    read: Mutex<(usize, Vec<Option<Hash>>)>,
}

impl Group {
    /// Notes one result. The last one brings out which files are the same.
    fn add(&self, n: usize, hash: Option<Hash>) -> Vec<Twins> {
        let mut read = self.read.lock().unwrap();
        read.0 += 1;
        read.1[n] = hash;
        if read.0 < self.files.len() {
            return Vec::new();
        }
        let mut same: HashMap<Hash, Vec<Twin>> = HashMap::new();
        for (file, hash) in self.files.iter().zip(&read.1) {
            if let Some(h) = hash {
                same.entry(*h).or_default().push(file.clone());
            }
        }
        same.retain(|_, files| files.len() > 1);
        same.into_iter()
            .map(|(hash, mut files)| {
                files.sort_by(|a, b| (a.created, &a.path).cmp(&(b.created, &b.path)));
                Twins {
                    length: self.length,
                    files,
                    hash,
                }
            })
            .collect()
    }
}

/// Looks up the true lengths in a folder, which the scan does not keep. This
/// opens none of the files.
fn list(f: &Folder, least: u64) -> Vec<Maybe> {
    let names: HashSet<&str> = f.names.iter().map(String::as_str).collect();
    let mut out = Vec::new();
    let Ok(dir) = win::open_dir(&win::wide(&f.path)) else {
        return out;
    };
    let _ = win::list(&dir, &mut win::ListBuffer::default(), |e| {
        let name = String::from_utf16_lossy(e.name);
        let fits = !e.is_dir() && !e.is_link() && !win::is_online_only(e.attributes);
        if fits && e.length >= least && names.contains(name.as_str()) {
            let exact = e.needs_exact_size().then(|| {
                let size = win::child_size(&dir, e.name, true)?;
                Some(size.0)
            });
            out.push(Maybe {
                path: join(&f.path, &name),
                disk: f.disk,
                bytes: exact.flatten().unwrap_or(e.allocated),
                created: e.created,
                length: e.length,
                needed: f.project || kind(&ending(&name)) == MODELS,
                ends: Mutex::default(),
            });
        }
    });
    out
}

/// Why a file is no good as a copy, whatever it holds.
fn unfit(l: &Looked) -> Option<&'static str> {
    if l.is_link() {
        Some("It now points to another place.")
    } else if win::is_online_only(l.attributes) {
        Some("It is only online now, so it takes up no space here.")
    } else if l.names > 1 {
        Some("It is one file in two places, so clearing one would free nothing.")
    } else {
        None
    }
}

/// Opens a file without letting Windows download it.
fn open(path: &str, share: u32) -> std::io::Result<(File, Looked)> {
    let mut wide = win::verbatim(&win::wide(path));
    wide.pop();
    let file = File::options()
        .read(true)
        .share_mode(share)
        .custom_flags(FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_SEQUENTIAL_SCAN)
        .open(std::ffi::OsString::from_wide(&wide))?;
    match win::look_at(file.as_raw_handle()) {
        Some(looked) => Ok((file, looked)),
        None => Err(std::io::Error::last_os_error()),
    }
}

/// Windows would not let us read it, or it changed while we did.
struct Unread;

/// Reads the start and the end of a file. Nothing if it is no good as a copy.
fn ends(m: &Maybe, buf: &mut [u8]) -> Result<Option<(Stamp, Hash)>, Unread> {
    let looked = win::look(&win::wide(&m.path)).map_err(|_| Unread)?;
    // Before opening it in any way that could start a download.
    if unfit(&looked).is_some() {
        return Ok(None);
    }
    let (file, now) = open(&m.path, SHARE_ALL).map_err(|_| Unread)?;
    let stamp = Stamp::of(&now);
    if stamp != Stamp::of(&looked) || unfit(&now).is_some() || now.length != m.length {
        return Err(Unread);
    }
    let part = PART.min(m.length);
    let mut sum = Sum::new();
    for at in [0, m.length - part] {
        let buf = &mut buf[..part as usize];
        fill(&file, buf, at).map_err(|_| Unread)?;
        sum.add(buf);
    }
    Ok(Some((stamp, sum.finish())))
}

/// Reads all of a file, or gives up if it is not what was seen before.
fn whole(f: &Twin, buf: &mut [u8], stop: Stop, on_read: &dyn Fn(u64)) -> Option<Hash> {
    let (file, now) = open(&f.path, SHARE_ALL).ok()?;
    let same = |l: &Looked| Stamp::of(l) == f.stamp && unfit(l).is_none();
    if !same(&now) {
        return None;
    }
    let hash = contents(&file, f.stamp.length, buf, stop, on_read)?;
    // Something may have written to it in the meantime.
    win::look_at(file.as_raw_handle())
        .filter(same)
        .map(|_| hash)
}

type Stop<'a> = &'a dyn Fn() -> bool;

fn contents(
    file: &File,
    length: u64,
    buf: &mut [u8],
    stop: Stop,
    on_read: &dyn Fn(u64),
) -> Option<Hash> {
    let mut sum = Sum::new();
    let mut at = 0;
    while at < length {
        if stop() {
            return None;
        }
        let some = (length - at).min(buf.len() as u64) as usize;
        fill(file, &mut buf[..some], at).ok()?;
        sum.add(&buf[..some]);
        at += some as u64;
        on_read(some as u64);
    }
    Some(sum.finish())
}

fn fill(file: &File, mut buf: &mut [u8], mut at: u64) -> std::io::Result<()> {
    while !buf.is_empty() {
        match file.seek_read(buf, at)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            n => {
                buf = &mut buf[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

/// SHA-256, which Windows has built in. No two different files are known to
/// give the same one. Should Windows ever fail at it, nothing may count as the
/// same, so this stops everything instead.
struct Sum(BCRYPT_HASH_HANDLE);

impl Sum {
    fn new() -> Sum {
        let mut h = null_mut();
        let made = unsafe {
            BCryptCreateHash(
                BCRYPT_SHA256_ALG_HANDLE,
                &mut h,
                null_mut(),
                0,
                null(),
                0,
                0,
            )
        };
        assert!(made >= 0, "Windows would not start a SHA-256 ({made:#x})");
        Sum(h)
    }
    fn add(&mut self, bytes: &[u8]) {
        let ok = unsafe { BCryptHashData(self.0, bytes.as_ptr(), bytes.len() as u32, 0) };
        assert!(ok >= 0, "Windows would not go on with a SHA-256 ({ok:#x})");
    }
    fn finish(self) -> Hash {
        let mut out = Hash::default();
        let ok = unsafe { BCryptFinishHash(self.0, out.as_mut_ptr(), out.len() as u32, 0) };
        assert!(ok >= 0, "Windows would not finish a SHA-256 ({ok:#x})");
        out
    }
}
impl Drop for Sum {
    fn drop(&mut self) {
        unsafe { BCryptDestroyHash(self.0) };
    }
}

// ---- clearing ----

/// Why a file is not moved.
enum Stays {
    Stopped,
    Because(String),
    /// It no longer holds what the others do.
    Differs,
}

impl Twins {
    /// Space that all but one of them use.
    pub fn extra(&self) -> u64 {
        let bytes = self.files.iter().map(|f| f.bytes);
        bytes.clone().sum::<u64>() - bytes.max().unwrap_or(0)
    }

    /// Which of them are still there, as far as a glance can tell.
    pub fn here(&self) -> Vec<usize> {
        let there = |f: &Twin| {
            let same = |l: Looked| {
                (l.length, l.modified) == (self.length, f.modified) && unfit(&l).is_none()
            };
            !f.differs && win::look(&win::wide(&f.path)).is_ok_and(same)
        };
        (0..self.files.len())
            .filter(|&n| there(&self.files[n]))
            .collect()
    }

    /// Moves the chosen files to the Recycle Bin, and tells `each` where a file
    /// is now or why it stayed. At least one that was not chosen has to be
    /// there still, with the same contents, or nothing moves.
    ///
    /// Marks the files that turn out to differ.
    pub fn clear(
        &mut self,
        chosen: &[usize],
        bin: &Recycler,
        stop: Stop,
        mut each: impl FnMut(&Twin, Result<String, String>),
    ) {
        let (go, stay): (Vec<_>, Vec<_>) = (0..self.files.len()).partition(|n| chosen.contains(n));
        let mut kept = None;
        for n in stay {
            // Nobody can change, move or delete this one until we are done.
            match self.hold(&self.files[n], FILE_SHARE_READ, stop) {
                Ok(held) => {
                    kept = Some(held);
                    break;
                }
                Err(Stays::Stopped) => return,
                Err(Stays::Because(_)) => {}
                Err(Stays::Differs) => self.files[n].differs = true,
            }
        }
        for n in go {
            let f = &self.files[n];
            let mut differs = false;
            let Some((_, keeper)) = &kept else {
                each(
                    f,
                    Err("No other copy could be confirmed, so this one stays.".into()),
                );
                continue;
            };
            if stop() {
                return;
            }
            // Windows may move this one meanwhile, but nobody can write to it.
            let result = match self.hold(f, FILE_SHARE_READ | FILE_SHARE_DELETE, stop) {
                Err(Stays::Stopped) => return,
                Err(Stays::Because(why)) => Err(why),
                Err(Stays::Differs) => {
                    differs = true;
                    Err("It has changed since it was compared.".into())
                }
                Ok((_, it)) if it.same_file(keeper) => {
                    Err("It is the same file as the one that stays.".into())
                }
                Ok((_held, _)) => bin.recycle(&f.path).map_err(|e| e.to_string()),
            };
            each(f, result);
            self.files[n].differs = differs;
        }
    }

    /// Opens a file so that others can't change it, and makes sure that it
    /// still holds what it did.
    fn hold(&self, f: &Twin, share: u32, stop: Stop) -> Result<(File, Stamp), Stays> {
        if f.differs {
            return Err(Stays::Differs);
        }
        let looked = win::look(&win::wide(&f.path)).map_err(|e| {
            Stays::Because(match e {
                OpenError::Gone => Kept::Gone.to_string(),
                OpenError::Denied => Kept::NeedsAdmin.to_string(),
                OpenError::Other(_) => "Windows would not open it.".into(),
            })
        })?;
        straight(&f.path).map_err(Stays::Because)?;
        if let Some(why) = unfit(&looked) {
            return Err(Stays::Because(why.into()));
        }
        let (file, now) = open(&f.path, share).map_err(|e| {
            Stays::Because(match e.raw_os_error().map(|c| c as u32) {
                Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => Kept::InUse.to_string(),
                Some(ERROR_ACCESS_DENIED) => Kept::NeedsAdmin.to_string(),
                _ => "Windows would not open it.".into(),
            })
        })?;
        let stamp = Stamp::of(&now);
        if now.length != self.length {
            return Err(Stays::Differs);
        }
        if stamp != Stamp::of(&looked) || unfit(&now).is_some() {
            return Err(Stays::Because("Something is changing it right now.".into()));
        }
        // Anything different, or a drive that can't say: read it again.
        if stamp != f.stamp || stamp.logged == 0 {
            let hash = contents(&file, self.length, &mut vec![0; CHUNK], stop, &|_| {});
            if stop() {
                return Err(Stays::Stopped);
            }
            match hash {
                None => return Err(Stays::Because("Windows could not read it.".into())),
                Some(h) if h != self.hash => return Err(Stays::Differs),
                Some(_) => {}
            }
        }
        Ok((file, stamp))
    }
}
