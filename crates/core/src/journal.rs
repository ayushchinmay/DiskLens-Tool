//! Windows' own change log for an NTFS drive (the USN journal). It says which
//! files and folders changed, by ID number, and needs no admin rights. It
//! only holds so much, and the oldest entries make room for new ones.

use crate::win::{self, wide, Handle};
use std::collections::{HashMap, HashSet};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Ioctl::*;
use windows_sys::Win32::System::IO::DeviceIoControl;

/// A place in the log. Everything after it is what has happened since.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mark {
    /// Windows gives a log a new number if it is ever started afresh.
    pub log: u64,
    pub at: i64,
}

#[derive(Clone, Copy, Debug)]
pub struct Entry {
    /// The file or folder that changed.
    pub id: u64,
    /// The folder it is in, or was in before a move.
    pub parent: u64,
    pub reason: u32,
    pub is_dir: bool,
    /// Windows file time.
    pub time: i64,
}

impl Entry {
    /// The last program using the file has let go of it.
    pub fn closed(&self) -> bool {
        self.reason & USN_REASON_CLOSE != 0
    }
    pub fn links_changed(&self) -> bool {
        self.reason & USN_REASON_HARD_LINK_CHANGE != 0
    }
}

/// The log no longer goes back far enough, or was started afresh.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lost;

pub struct Journal {
    pub(crate) drive: Handle,
    pub first: Mark,
    /// Where the next entry will go.
    pub end: Mark,
    /// Room Windows gives the log, in bytes.
    pub room: u64,
}

impl Journal {
    /// Opens the log of the drive that `path` is on. `None` if it has none.
    pub fn open(path: &str) -> Option<Journal> {
        let letter = path.get(..2).filter(|p| p.ends_with(':'))?;
        let name: Vec<u16> = wide(&format!("\\\\.\\{letter}"))
            .into_iter()
            .chain([0])
            .collect();
        unsafe {
            let drive = CreateFileW(
                name.as_ptr(),
                FILE_TRAVERSE | SYNCHRONIZE,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                null(),
                OPEN_EXISTING,
                0,
                null_mut(),
            );
            if drive == INVALID_HANDLE_VALUE {
                return None;
            }
            let drive = Handle(drive);
            let mut d: USN_JOURNAL_DATA_V0 = zeroed();
            let mut n = 0;
            let ok = DeviceIoControl(
                drive.raw(),
                FSCTL_QUERY_USN_JOURNAL,
                null(),
                0,
                &mut d as *mut _ as *mut _,
                size_of::<USN_JOURNAL_DATA_V0>() as u32,
                &mut n,
                null_mut(),
            );
            if ok == 0 {
                return None;
            }
            let log = d.UsnJournalID;
            Some(Journal {
                drive,
                first: Mark {
                    log,
                    at: d.FirstUsn.max(d.LowestValidUsn),
                },
                end: Mark { log, at: d.NextUsn },
                room: d.MaximumSize,
            })
        }
    }

    /// Calls `each` for every entry from `from` up to when the log was opened.
    pub fn read(&self, from: Mark, mut each: impl FnMut(Entry)) -> Result<(), Lost> {
        if from.log != self.end.log || from.at < self.first.at || from.at > self.end.at {
            return Err(Lost);
        }
        let mut ask: READ_USN_JOURNAL_DATA_V0 = unsafe { zeroed() };
        ask.StartUsn = from.at;
        ask.ReasonMask = u32::MAX;
        ask.UsnJournalID = from.log;
        let mut buf = vec![0u64; 1 << 17];
        while ask.StartUsn < self.end.at {
            let mut n = 0u32;
            let ok = unsafe {
                DeviceIoControl(
                    self.drive.raw(),
                    FSCTL_READ_UNPRIVILEGED_USN_JOURNAL,
                    &ask as *const _ as *const _,
                    size_of::<READ_USN_JOURNAL_DATA_V0>() as u32,
                    buf.as_mut_ptr() as *mut _,
                    (buf.len() * 8) as u32,
                    &mut n,
                    null_mut(),
                )
            };
            // Usually that the entries were overwritten while we read.
            if ok == 0 || n < 8 {
                return Err(Lost);
            }
            let base = buf.as_ptr() as *const u8;
            let mut at = 8usize;
            while at + size_of::<USN_RECORD_V2>() <= n as usize {
                // SAFETY: Windows filled `n` bytes with 8-byte aligned records,
                // each giving its own length. Checked before use below.
                let r = unsafe { &*(base.add(at) as *const USN_RECORD_V2) };
                if r.MajorVersion != 2 || (r.RecordLength as usize) < 60 {
                    return Err(Lost);
                }
                each(Entry {
                    id: r.FileReferenceNumber,
                    parent: r.ParentFileReferenceNumber,
                    reason: r.Reason,
                    is_dir: r.FileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0,
                    time: r.TimeStamp,
                });
                at += r.RecordLength as usize;
            }
            // The answer starts with where to carry on from.
            let next = buf[0] as i64;
            if next <= ask.StartUsn {
                return Ok(());
            }
            ask.StartUsn = next;
        }
        Ok(())
    }
}

/// What has changed since a scan, boiled down to what a refresh must reread.
/// Small enough to keep up to date while the app is open, so a log that only
/// reaches back an hour doesn't matter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Trail {
    /// Everything up to here is in the lists below.
    pub upto: Mark,
    /// Folders where something changed.
    pub folders: HashSet<u64>,
    /// Files that gained or lost a name.
    pub linked: HashSet<u64>,
    /// Files still being written, with their folder and when they were first
    /// seen so. Windows logs such a file once, however much it then grows.
    pub open: HashMap<u64, (u64, i64)>,
}

/// Past this, rereading costs about as much as a full scan.
const TOO_MANY: usize = 400_000;

impl Trail {
    /// The state of a drive about to be scanned in full: nothing has changed
    /// yet, but some files are already being written.
    pub fn start(log: &Journal) -> Trail {
        let mut t = Trail::default();
        // If the log is rolling over this minute, only that is missed.
        let _ = log.read(log.first, |e| t.note_open(e));
        t.upto = log.end;
        t.settle();
        t
    }

    /// The state of a drive at an earlier moment, in Windows file time.
    /// Whatever changed after it is listed.
    pub fn since(log: &Journal, moment: i64) -> Result<Trail, Lost> {
        let mut t = Trail::default();
        // Older entries were dropped, so the first one left must be from before.
        let mut reaches = log.first.at == 0;
        log.read(log.first, |e| {
            reaches |= e.time < moment;
            if e.time >= moment {
                t.note(&e);
            }
            t.note_open(e);
        })?;
        t.upto = log.end;
        let started = win::started();
        t.open.retain(|_, o| o.1 >= started);
        if reaches && t.folders.len() <= TOO_MANY {
            Ok(t)
        } else {
            Err(Lost)
        }
    }

    /// Adds everything that happened up to when `log` was opened.
    pub fn follow(&mut self, log: &Journal) -> Result<(), Lost> {
        log.read(self.upto, |e| {
            self.note(&e);
            self.note_open(e);
        })?;
        self.upto = log.end;
        if self.folders.len() > TOO_MANY {
            return Err(Lost);
        }
        Ok(())
    }

    fn note(&mut self, e: &Entry) {
        self.folders.insert(e.parent);
        if e.is_dir {
            self.folders.insert(e.id);
        } else if e.links_changed() {
            self.linked.insert(e.id);
        }
    }

    fn note_open(&mut self, e: Entry) {
        if e.is_dir {
        } else if e.closed() {
            self.open.remove(&e.id);
        } else {
            self.open.entry(e.id).or_insert((e.parent, e.time)).0 = e.parent;
        }
    }

    /// Call once everything listed has been reread.
    pub(crate) fn settle(&mut self) {
        self.folders = HashSet::new();
        self.linked = HashSet::new();
        let started = win::started();
        self.open.retain(|_, o| o.1 >= started);
    }
}
