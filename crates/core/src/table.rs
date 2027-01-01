//! Reads an NTFS drive's own table of files (the MFT) from start to end,
//! rather than asking Windows for one folder after another. Much quicker, but
//! Windows only lets an administrator do it. It only ever reads.
//!
//! The table on the disk can be a little behind what Windows has in memory.
//! So [`Trail::since`](crate::journal::Trail::since) and a refresh belong
//! after it: together they give what [`scan`](crate::scan()) gives, and the
//! folders only Windows itself may open as well.

use crate::scan::{count_once, renumber, Progress, Totals, BIG_FILE};
use crate::tree::{BigFile, Dir, DirId, Name, Tree, LINK, NO_PARENT, WHOLE};
use crate::win;
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use windows_sys::Win32::Storage::FileSystem::*;

#[derive(Debug)]
pub enum TableError {
    Cancelled,
    /// Windows only lets an administrator read a drive this way.
    NeedsAdmin,
    NotNtfs,
    /// Something in the table makes no sense, so the numbers could be wrong.
    Damaged(&'static str),
    Io(io::Error),
}

impl std::fmt::Display for TableError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            TableError::Cancelled => f.write_str("The scan was stopped."),
            TableError::NeedsAdmin => f.write_str("Only an administrator can read it this way."),
            TableError::NotNtfs => f.write_str("This drive does not use NTFS."),
            TableError::Damaged(what) => write!(f, "The drive's file table looks wrong: {what}."),
            TableError::Io(e) => write!(f, "The drive could not be read: {e}"),
        }
    }
}
impl std::error::Error for TableError {}

impl From<io::Error> for TableError {
    fn from(e: io::Error) -> Self {
        match e.kind() {
            io::ErrorKind::PermissionDenied => TableError::NeedsAdmin,
            _ => TableError::Io(e),
        }
    }
}

/// Reads the drive with this letter.
pub fn read_drive(root: &str, threads: usize, progress: &Progress) -> Result<Tree, TableError> {
    let letter = root.get(..2).unwrap_or_default().to_string();
    let open = || {
        File::options()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .custom_flags(FILE_FLAG_NO_BUFFERING)
            .open(format!("\\\\.\\{letter}"))
    };
    read(root, &open, threads, progress)
}

/// How much to read at once.
const PIECE: u64 = 4 << 20;

/// `open` gives the whole drive, or a copy of one, as a file.
pub fn read(
    root: &str,
    open: &(impl Fn() -> io::Result<File> + Sync),
    threads: usize,
    progress: &Progress,
) -> Result<Tree, TableError> {
    let layout = Layout::of(&open()?)?;
    let pieces = layout.size.div_ceil(PIECE);
    let next = AtomicU64::new(0);
    let work = || -> Result<Seen, TableError> {
        win::lower_priority();
        let room = PIECE.min(layout.size) as usize;
        let (disk, mut buf) = (open()?, Aligned::new(room));
        let mut seen = Seen::default();
        loop {
            if progress.cancel.load(Relaxed) {
                return Err(TableError::Cancelled);
            }
            let at = next.fetch_add(1, Relaxed) * PIECE;
            if at >= layout.size {
                return Ok(seen);
            }
            let len = PIECE.min(layout.size - at) as usize;
            layout.fetch(&disk, &mut buf, at, len)?;
            let (files, dirs, bytes) = seen.so_far();
            for (n, record) in buf.get(len).chunks_exact_mut(layout.record).enumerate() {
                seen.record(at / layout.record as u64 + n as u64, record, layout.cluster);
            }
            let now = seen.so_far();
            progress.files.fetch_add(now.0 - files, Relaxed);
            progress.dirs.fetch_add(now.1 - dirs, Relaxed);
            progress.bytes.fetch_add(now.2 - bytes, Relaxed);
        }
    };
    let threads = (threads as u64).clamp(1, pieces.max(1));
    let all = std::thread::scope(|s| {
        let workers: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        let done = workers
            .into_iter()
            .map(|w| w.join().expect("worker panicked"));
        done.collect::<Result<Vec<Seen>, _>>()
    })?;
    build(root, all, layout.size / layout.record as u64)
}

/// Where the table is on the disk.
struct Layout {
    cluster: u64,
    record: usize,
    /// Bytes of the table that hold something.
    size: u64,
    /// Bytes on the whole drive.
    drive: u64,
    /// Place in the table, place on the disk, and length of each part.
    runs: Vec<(u64, u64, u64)>,
}

impl Layout {
    fn of(disk: &File) -> Result<Layout, TableError> {
        let mut first = Aligned::new(4096);
        exactly(disk, first.get(4096), 0)?;
        let b = &*first.get(512);
        if &b[3..11] != b"NTFS    " {
            return Err(TableError::NotNtfs);
        }
        let sector = u16_at(b, 11) as u64;
        // Big numbers stand for powers of two here.
        let per_cluster = match b[13] {
            n @ 0..=128 => n as u64,
            n => 1 << (256 - n as u32).min(20),
        };
        let cluster = sector * per_cluster;
        let record = match b[0x40] as i8 {
            n if n > 0 => n as u64 * cluster,
            n => 1 << (-(n as i32)).min(20),
        };
        let fits = |n: u64, most: u64| n.is_power_of_two() && (512..=most).contains(&n);
        if !fits(sector, 4096) || !fits(cluster, 2 << 20) || !fits(record, 64 << 10) {
            return Err(TableError::Damaged("sizes"));
        }
        let start = u64_at(b, 0x30).checked_mul(cluster);
        let start = start.ok_or(TableError::Damaged("place"))?;
        let mut l = Layout {
            cluster,
            record: record as usize,
            size: record,
            drive: u64_at(b, 0x28).saturating_mul(sector),
            runs: vec![(0, start, record.max(cluster))],
        };
        l.find_parts(disk, sector as usize)?;
        Ok(l)
    }

    /// The table's first entry says where the rest of it is. If that takes
    /// more room than one entry has, others carry on from there.
    fn find_parts(&mut self, disk: &File, sector: usize) -> Result<(), TableError> {
        let bad = || TableError::Damaged("its own entry");
        let mut buf = Aligned::new(self.record.max(sector));
        let mut entry = |l: &Layout, n: u64| -> Result<Vec<u8>, TableError> {
            let at = n.saturating_mul(l.record as u64);
            l.fetch(disk, &mut buf, at, l.record)?;
            let r = buf.get(l.record);
            mend(r).then(|| r.to_vec()).ok_or_else(bad)
        };
        let first = entry(self, 0)?;
        let mut more = None;
        for a in Attributes::of(&first) {
            match a.kind {
                DATA if a.name.is_empty() && a.from() == Some(0) => {
                    let (size, filled) = (a.u64(0x30), a.u64(0x38));
                    let size = size.zip(filled).map(|(s, f)| s.min(f)).ok_or_else(bad)?;
                    self.runs = a.runs(self.cluster, 0).ok_or_else(bad)?;
                    self.size = size - size % self.record as u64;
                }
                LIST => more = Some(a),
                _ => {}
            }
        }
        if let Some(a) = more {
            let list = match a.value() {
                Some(v) => v.to_vec(),
                None => {
                    let size = a.u64(0x30).filter(|&s| s <= 1 << 20).ok_or_else(bad)?;
                    let runs = a.runs(self.cluster, 0).ok_or_else(bad)?;
                    let whole = size.next_multiple_of(sector as u64) as usize;
                    let mut b = Aligned::new(whole);
                    fetch(disk, &runs, b.get(whole), 0)?;
                    b.get(size as usize).to_vec()
                }
            };
            let mut at = 0;
            while let Some(e) = list.get(at..).filter(|e| e.len() >= 26) {
                let (from, holder) = (u64_at(e, 8), u64_at(e, 16) & NUMBER);
                if u32_at(e, 0) == DATA && e[6] == 0 && from > 0 {
                    let record = entry(self, holder)?;
                    let part = Attributes::of(&record)
                        .find(|a| a.kind == DATA && a.name.is_empty() && a.from() == Some(from));
                    let begin = from.checked_mul(self.cluster).ok_or_else(bad)?;
                    let runs = part.and_then(|a| a.runs(self.cluster, begin));
                    self.runs.extend(runs.ok_or_else(bad)?);
                }
                match u16_at(e, 4) {
                    0 => break,
                    n => at += n as usize,
                }
            }
        }
        // Every part must follow on from the one before, up to the end.
        let mut end = 0;
        for r in &self.runs {
            let fits = r.1.checked_add(r.2).is_some_and(|e| e <= self.drive);
            if r.0 != end || !fits {
                return Err(bad());
            }
            end += r.2;
        }
        if self.size == 0 || end < self.size {
            return Err(bad());
        }
        Ok(())
    }

    fn fetch(&self, disk: &File, buf: &mut Aligned, at: u64, len: usize) -> io::Result<()> {
        fetch(disk, &self.runs, buf.get(len), at)
    }
}

/// Reads part of something that lies in pieces across the disk.
fn fetch(disk: &File, runs: &[(u64, u64, u64)], buf: &mut [u8], at: u64) -> io::Result<()> {
    let mut done = 0;
    while done < buf.len() {
        let now = at + done as u64;
        let run = runs.iter().find(|r| (r.0..r.0 + r.2).contains(&now));
        let &(from, place, len) = run.ok_or(io::ErrorKind::UnexpectedEof)?;
        let n = (buf.len() - done).min((from + len - now) as usize);
        exactly(disk, &mut buf[done..done + n], place + (now - from))?;
        done += n;
    }
    Ok(())
}

fn exactly(disk: &File, mut buf: &mut [u8], mut at: u64) -> io::Result<()> {
    while !buf.is_empty() {
        match disk.seek_read(buf, at)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => (buf, at) = (&mut buf[n..], at + n as u64),
        }
    }
    Ok(())
}

/// Memory at an address that suits reading straight from a disk.
struct Aligned(Vec<u8>, usize);
impl Aligned {
    fn new(len: usize) -> Aligned {
        let all = vec![0u8; len + 4096];
        let skip = all.as_ptr().align_offset(4096);
        Aligned(all, skip)
    }
    fn get(&mut self, len: usize) -> &mut [u8] {
        &mut self.0[self.1..self.1 + len]
    }
}

// ---- one entry of the table ----

const ABOUT: u32 = 0x10;
const LIST: u32 = 0x20;
const NAME: u32 = 0x30;
const DATA: u32 = 0x80;
const REPARSE: u32 = 0xC0;
/// A file's ID is its place in the table, with how often that place has been
/// used in the upper 16 bits.
const NUMBER: u64 = (1 << 48) - 1;
/// The drive's top folder is always here, and the table itself and a few
/// others around it, which Windows never lists.
const TOP: u64 = 5;
const WINDOWS_OWN: u64 = 16;
/// Where Windows' newer compression keeps a file's contents.
const PACKED: &str = "WofCompressedData";

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// Every 512 bytes end in a check mark, with what belongs there kept at the
/// front. Puts it back. `false` if this is no entry, or only half written.
fn mend(r: &mut [u8]) -> bool {
    if r.len() < 512 || &r[..4] != b"FILE" {
        return false;
    }
    let (marks, count) = (u16_at(r, 4) as usize, u16_at(r, 6) as usize);
    if count != r.len() / 512 + 1 || marks + count * 2 > 510 {
        return false;
    }
    let mark = [r[marks], r[marks + 1]];
    for n in 1..count {
        let end = n * 512 - 2;
        if r[end..end + 2] != mark {
            return false;
        }
        r.copy_within(marks + n * 2..marks + n * 2 + 2, end);
    }
    true
}

struct Attribute<'a> {
    kind: u32,
    /// The name's bytes. Most have none.
    name: &'a [u8],
    all: &'a [u8],
}

struct Attributes<'a>(&'a [u8]);
impl<'a> Attributes<'a> {
    /// `record` must have passed [`mend`].
    fn of(record: &'a [u8]) -> Self {
        let (from, to) = (u16_at(record, 0x14) as usize, u32_at(record, 0x18) as usize);
        Attributes(record.get(from..to.min(record.len())).unwrap_or_default())
    }
}
impl<'a> Iterator for Attributes<'a> {
    type Item = Attribute<'a>;
    fn next(&mut self) -> Option<Attribute<'a>> {
        let head = self.0.get(..16)?;
        let (kind, len) = (u32_at(head, 0), u32_at(head, 4) as usize);
        if kind == u32::MAX || len < 16 {
            return None;
        }
        let (all, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        let (at, chars) = (u16_at(all, 10) as usize, all[9] as usize);
        let name = all.get(at..at + chars * 2)?;
        Some(Attribute { kind, name, all })
    }
}

impl<'a> Attribute<'a> {
    fn inside(&self) -> bool {
        self.all[8] == 0
    }
    /// The contents, if they are kept in the entry itself.
    fn value(&self) -> Option<&'a [u8]> {
        let head = self.all.get(..0x16).filter(|_| self.inside())?;
        let (len, at) = (u32_at(head, 0x10) as usize, u16_at(head, 0x14) as usize);
        self.all.get(at..at.checked_add(len)?)
    }
    /// Otherwise, which block of the contents this part starts with.
    fn from(&self) -> Option<u64> {
        (!self.inside()).then(|| self.u64(0x10)).flatten()
    }
    fn u64(&self, at: usize) -> Option<u64> {
        self.all.get(at..at + 8).map(|b| u64_at(b, 0))
    }
    /// Space on the disk and length, for the part that starts the contents.
    fn size(&self, cluster: u64) -> Option<Size> {
        if let Some(v) = self.value() {
            let len = v.len() as u64;
            return Some(Size {
                // How Windows lists what is small enough to live in the table.
                given: len.next_multiple_of(8),
                taken: len.next_multiple_of(cluster),
                len,
            });
        }
        if self.from()? != 0 {
            return None;
        }
        const SHRUNK: u16 = 0x0001 | 0x8000;
        let (given, len) = (self.u64(0x28)?, self.u64(0x30)?);
        let taken = match u16_at(self.all, 12) & SHRUNK {
            0 => given,
            _ => self.u64(0x40).unwrap_or(given),
        };
        Some(Size { given, taken, len })
    }

    /// Where the contents are. `None` if that makes no sense, or for holes,
    /// which the table can't have.
    fn runs(&self, cluster: u64, begin: u64) -> Option<Vec<(u64, u64, u64)>> {
        let mut b = self
            .all
            .get(u16_at(self.all.get(..0x22)?, 0x20) as usize..)?;
        let (mut out, mut at, mut place) = (Vec::new(), begin, 0i64);
        while let Some((&head, rest)) = b.split_first().filter(|h| *h.0 != 0) {
            let (n, m) = ((head & 15) as usize, (head >> 4) as usize);
            if n == 0 || m == 0 || n > 8 || m > 8 || rest.len() < n + m {
                return None;
            }
            let number = |b: &[u8]| {
                let below = b[b.len() - 1] as i8 as i64;
                let bytes = b.iter().rev().skip(1);
                bytes.fold(below, |all, &b| all << 8 | b as i64)
            };
            let blocks = u64::try_from(number(&rest[..n])).ok()?;
            place = place.checked_add(number(&rest[n..n + m]))?;
            let len = blocks.checked_mul(cluster).filter(|&l| l > 0)?;
            out.push((at, u64::try_from(place).ok()?.checked_mul(cluster)?, len));
            at = at.checked_add(len)?;
            b = &rest[n + m..];
        }
        Some(out)
    }
}

#[derive(Clone, Copy, Default)]
struct Size {
    /// Room set aside for the contents.
    given: u64,
    /// What they really take up, if shrunken.
    taken: u64,
    len: u64,
}

/// What one or more entries say about a file or folder.
#[derive(Default)]
struct Item {
    number: u64,
    /// Upper part of its ID. 0 until its main entry has been met.
    uses: u16,
    is_dir: bool,
    attributes: u32,
    created: i64,
    modified: i64,
    tag: u32,
    size: Option<Size>,
    packed: Option<Size>,
    /// The ID of the folder, and the name there.
    names: Vec<(u64, Name)>,
}

impl Item {
    fn add(&mut self, a: &Attribute, cluster: u64, text: &mut Vec<u16>) {
        match a.kind {
            ABOUT => {
                if let Some(v) = a.value().filter(|v| v.len() >= 0x24) {
                    self.created = u64_at(v, 0) as i64;
                    self.modified = u64_at(v, 8) as i64;
                    self.attributes = u32_at(v, 0x20);
                }
            }
            NAME => {
                const SHORT_ONLY: u8 = 2;
                let Some(v) = a.value().filter(|v| v.len() >= 0x42) else {
                    return;
                };
                let name = v.get(0x42..0x42 + v[0x40] as usize * 2);
                if let Some(name) = name.filter(|_| v[0x41] != SHORT_ONLY) {
                    let start = text.len() as u32;
                    text.extend(
                        name.as_chunks::<2>()
                            .0
                            .iter()
                            .map(|c| u16::from_le_bytes(*c)),
                    );
                    let len = v[0x40] as u16;
                    self.names.push((u64_at(v, 0), Name { start, len }));
                    if self.tag == 0 {
                        self.tag = u32_at(v, 0x3C);
                    }
                }
            }
            DATA if a.name.is_empty() => self.size = a.size(cluster).or(self.size),
            DATA if a
                .name
                .iter()
                .copied()
                .eq(PACKED.bytes().flat_map(|b| [b, 0])) =>
            {
                self.packed = a.size(cluster).or(self.packed);
            }
            REPARSE => {
                if let Some(v) = a.value().filter(|v| v.len() >= 4) {
                    self.tag = u32_at(v, 0);
                }
            }
            _ => {}
        }
    }

    fn id(&self) -> u64 {
        (self.uses as u64) << 48 | self.number
    }

    /// Space on disk and length, as the normal scan would say.
    fn bytes(&self) -> (u64, u64) {
        let Some(s) = self.size else { return (0, 0) };
        if let Some(p) = self.packed {
            return (p.taken.min(s.len), s.len);
        }
        let shrunken = self.attributes & (FILE_ATTRIBUTE_COMPRESSED | FILE_ATTRIBUTE_SPARSE_FILE);
        if shrunken != 0 || (s.given == 0 && s.len > 0) {
            return (s.taken.min(s.len), s.len);
        }
        (s.given, s.len)
    }
}

/// What one worker found. Folders are still named by their IDs.
#[derive(Default)]
struct Seen {
    text: Vec<u16>,
    dirs: Vec<(u64, u64, Name, u8)>,
    own: HashMap<u64, Totals>,
    files: Vec<(u64, BigFile)>,
    /// Files with several names: file, folder and size.
    linked: Vec<(u64, u64, u64)>,
    /// Too much to say for one entry. Put together at the end.
    parts: Vec<Item>,
    counted: (u64, u64),
}

impl Seen {
    fn so_far(&self) -> (u64, u64, u64) {
        (self.counted.0, self.dirs.len() as u64, self.counted.1)
    }

    fn record(&mut self, number: u64, r: &mut [u8], cluster: u64) {
        const IN_USE: u16 = 1;
        const FOLDER: u16 = 2;
        // Half-written ones are changing now, so the refresh looks at them.
        if !mend(r) || u16_at(r, 0x16) & IN_USE == 0 {
            return;
        }
        let main = u64_at(r, 0x20);
        let mut item = Item {
            number,
            uses: u16_at(r, 0x10),
            is_dir: u16_at(r, 0x16) & FOLDER != 0,
            ..Item::default()
        };
        if main != 0 {
            (item.number, item.uses) = (main & NUMBER, 0);
        }
        if item.number < WINDOWS_OWN && item.number != TOP {
            return;
        }
        let mut whole = main == 0;
        for a in Attributes::of(r) {
            whole &= a.kind != LIST;
            item.add(&a, cluster, &mut self.text);
        }
        if whole {
            self.keep(item);
        } else {
            self.parts.push(item);
        }
    }

    fn keep(&mut self, item: Item) {
        let id = item.id();
        if item.is_dir {
            let reparse = item.attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0;
            let link = reparse && item.tag & win::NAME_SURROGATE != 0;
            if let Some(&(up, name)) = item.names.first() {
                self.dirs.push((id, up, name, if link { LINK } else { 0 }));
            }
            return;
        }
        let (bytes, len) = item.bytes();
        for (n, &(up, name)) in item.names.iter().enumerate() {
            let t = self.own.entry(up).or_default();
            t.bytes += bytes;
            t.waste += bytes.saturating_sub(len);
            t.files += 1;
            t.newest = t.newest.max(item.modified);
            self.counted.0 += 1;
            self.counted.1 += if n == 0 { bytes } else { 0 };
            if bytes >= BIG_FILE {
                let file = BigFile {
                    id,
                    name,
                    parent: NO_PARENT,
                    bytes,
                    modified: item.modified,
                    created: item.created,
                };
                self.files.push((up, file));
            }
            if item.names.len() > 1 && bytes > 0 {
                self.linked.push((id, up, bytes));
            }
        }
    }
}

// ---- putting it together ----

fn build(root: &str, mut all: Vec<Seen>, entries: u64) -> Result<Tree, TableError> {
    join_parts(&mut all);
    let count = all.iter().map(|s| s.dirs.len()).sum::<usize>();
    let mut dirs = Vec::with_capacity(count + 1);
    dirs.push(Dir {
        parent: NO_PARENT,
        flags: WHOLE,
        ..Dir::default()
    });
    // By place in the table: which folder it is, if it is one.
    let mut place = vec![NO_PARENT; entries as usize];
    let mut ids = vec![0u64];
    let (mut names, mut ups) = (Vec::new(), vec![0u64]);
    let mut bases = Vec::new();
    for s in &mut all {
        let base = names.len() as u32;
        bases.push(base);
        names.append(&mut s.text);
        for &(id, up, mut name, flags) in &s.dirs {
            let Some(at) = place.get_mut((id & NUMBER) as usize) else {
                return Err(TableError::Damaged("a folder's number"));
            };
            if id & NUMBER == TOP {
                (*at, ids[0]) = (0, id);
                continue;
            }
            *at = dirs.len() as DirId;
            name.start += base;
            ids.push(id);
            ups.push(up);
            dirs.push(Dir {
                name,
                flags,
                file_id: id,
                parent: NO_PARENT,
                ..Dir::default()
            });
        }
    }
    if ids[0] == 0 {
        return Err(TableError::Damaged("no top folder"));
    }
    // The folder with this ID, unless it is gone and its place was reused.
    let find = |id: u64| {
        let at = *place.get((id & NUMBER) as usize)?;
        (at != NO_PARENT && ids[at as usize] == id).then_some(at)
    };
    for (d, &up) in dirs.iter_mut().zip(&ups).skip(1) {
        d.parent = find(up).unwrap_or(NO_PARENT);
    }
    let (mut files, mut linked) = (Vec::new(), Vec::new());
    for (s, base) in all.into_iter().zip(bases) {
        for (up, t) in s.own {
            if let Some(at) = find(up) {
                let d = &mut dirs[at as usize];
                d.own_bytes += t.bytes;
                d.own_waste += t.waste;
                d.own_files += t.files;
                d.own_newest = d.own_newest.max(t.newest);
            }
        }
        for (up, mut f) in s.files {
            if let Some(at) = find(up) {
                f.parent = at;
                f.name.start += base;
                files.push(f);
            }
        }
        let known = |&(id, up, bytes): &(u64, u64, u64)| Some((id, find(up)?, bytes));
        linked.extend(s.linked.iter().filter_map(known));
    }
    let (mut dirs, names) = renumber(&dirs, &names, &mut files, &mut linked);
    // Every name has the one size that the file's entry gave.
    let linked = count_once(&mut dirs, &names, &mut files, linked, |_| None);
    Ok(Tree::new(win::wide(root), dirs, files, names, linked))
}

/// Joins what several entries say about one file.
fn join_parts(all: &mut Vec<Seen>) {
    let mut joined = Seen::default();
    let mut items: HashMap<u64, Item> = HashMap::new();
    for s in all.iter_mut() {
        for p in std::mem::take(&mut s.parts) {
            let item = items.entry(p.number).or_insert_with(|| Item {
                number: p.number,
                ..Item::default()
            });
            if p.uses != 0 {
                (item.uses, item.is_dir) = (p.uses, p.is_dir);
            }
            if p.created != 0 || p.attributes != 0 {
                (item.created, item.modified) = (p.created, p.modified);
                item.attributes = p.attributes;
            }
            item.tag = if p.tag != 0 { p.tag } else { item.tag };
            item.size = p.size.or(item.size);
            item.packed = p.packed.or(item.packed);
            for (up, name) in p.names {
                let start = joined.text.len() as u32;
                let from = name.start as usize;
                let text = &s.text[from..from + name.len as usize];
                joined.text.extend_from_slice(text);
                item.names.push((up, Name { start, ..name }));
            }
        }
    }
    for item in items.into_values().filter(|i| i.uses != 0) {
        joined.keep(item);
    }
    all.push(joined);
}
