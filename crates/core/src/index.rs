//! The saved result of a scan, so the app can show it the moment it opens.
//! A damaged or unfamiliar file is refused, never half-read.

use crate::journal::{Mark, Trail};
use crate::tree::{BigFile, Dir, Linked, Name, Tree, NO_PARENT};
use std::io;
use std::path::Path;

const MAGIC: &[u8; 4] = b"DLX4";
/// Older ones are still read, but can't be refreshed. The first had no
/// creation dates, and neither had what a refresh needs.
const DATED: &[u8; 4] = b"DLX3";
const OLDEST: &[u8; 4] = b"DLX2";
const TRAIL: &[u8; 4] = b"DLT1";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ScanInfo {
    pub volume_id: String,
    /// Seconds since 1970.
    pub scanned_at: i64,
    pub took_ms: u64,
    /// What Windows said was in use when the scan finished.
    pub used: u64,
    /// When every folder was last visited. Later refreshes only move
    /// `scanned_at`.
    pub full_at: i64,
    /// Names the trail that goes with this scan.
    pub mark: Mark,
}

pub fn save(path: &Path, info: &ScanInfo, tree: &Tree) -> io::Result<()> {
    write(path, MAGIC, &body(info, tree))
}

/// The same as one piece of memory, to hand to another program.
pub fn to_bytes(info: &ScanInfo, tree: &Tree) -> Vec<u8> {
    let body = body(info, tree);
    [MAGIC, &crc32fast::hash(&body).to_le_bytes(), &body[..]].concat()
}

pub fn from_bytes(data: &[u8]) -> Option<(ScanInfo, Tree)> {
    parse(data)
}

fn body(info: &ScanInfo, tree: &Tree) -> Vec<u8> {
    let mut b = Vec::with_capacity(64 + tree.dirs.len() * 63 + tree.names.len() * 2);
    let id = info.volume_id.as_bytes();
    put(&mut b, &(id.len() as u32).to_le_bytes());
    put(&mut b, id);
    put(&mut b, &info.scanned_at.to_le_bytes());
    put(&mut b, &info.took_ms.to_le_bytes());
    put(&mut b, &info.used.to_le_bytes());
    put(&mut b, &info.full_at.to_le_bytes());
    put_mark(&mut b, info.mark);
    put_wide(&mut b, &tree.root);
    put_wide(&mut b, &tree.names);
    put(&mut b, &(tree.dirs.len() as u32).to_le_bytes());
    for d in &tree.dirs {
        put(&mut b, &d.name.start.to_le_bytes());
        put(&mut b, &d.name.len.to_le_bytes());
        put(&mut b, &d.parent.to_le_bytes());
        put(&mut b, &[d.flags]);
        put(&mut b, &d.file_id.to_le_bytes());
        put(&mut b, &d.own_bytes.to_le_bytes());
        put(&mut b, &d.own_files.to_le_bytes());
        put(&mut b, &d.shared_bytes.to_le_bytes());
        put(&mut b, &d.own_waste.to_le_bytes());
        put(&mut b, &d.own_newest.to_le_bytes());
    }
    for list in [&tree.files, &tree.linked.files] {
        put(&mut b, &(list.len() as u32).to_le_bytes());
        for f in list {
            put(&mut b, &f.id.to_le_bytes());
            put(&mut b, &f.name.start.to_le_bytes());
            put(&mut b, &f.name.len.to_le_bytes());
            put(&mut b, &f.parent.to_le_bytes());
            put(&mut b, &f.bytes.to_le_bytes());
            put(&mut b, &f.modified.to_le_bytes());
            put(&mut b, &f.created.to_le_bytes());
        }
    }
    put(&mut b, &(tree.linked.names.len() as u32).to_le_bytes());
    for &(id, dir, bytes) in &tree.linked.names {
        put(&mut b, &id.to_le_bytes());
        put(&mut b, &dir.to_le_bytes());
        put(&mut b, &bytes.to_le_bytes());
    }
    b
}

/// Keeps a trail beside its scan. `since` is that scan's [`ScanInfo::mark`].
pub fn save_trail(path: &Path, since: Mark, trail: &Trail) -> io::Result<()> {
    let mut b = Vec::new();
    put_mark(&mut b, since);
    put_mark(&mut b, trail.upto);
    for list in [&trail.folders, &trail.linked] {
        put(&mut b, &(list.len() as u32).to_le_bytes());
        for id in list {
            put(&mut b, &id.to_le_bytes());
        }
    }
    put(&mut b, &(trail.open.len() as u32).to_le_bytes());
    for (id, (folder, time)) in &trail.open {
        put(&mut b, &id.to_le_bytes());
        put(&mut b, &folder.to_le_bytes());
        put(&mut b, &time.to_le_bytes());
    }
    write(path, TRAIL, &b)
}

/// The trail for the scan with this mark, or `None` if there isn't one.
pub fn load_trail(path: &Path, since: Mark) -> Option<Trail> {
    let data = std::fs::read(path).ok()?;
    let (magic, body) = check(&data)?;
    let mut r = Reader(body);
    if magic != TRAIL || since == Mark::default() || r.mark()? != since {
        return None;
    }
    let mut t = Trail {
        upto: r.mark()?,
        ..Trail::default()
    };
    for list in [&mut t.folders, &mut t.linked] {
        for _ in 0..r.u32()? {
            list.insert(r.u64()?);
        }
    }
    for _ in 0..r.u32()? {
        t.open.insert(r.u64()?, (r.u64()?, r.i64()?));
    }
    r.0.is_empty().then_some(t)
}

fn write(path: &Path, magic: &[u8; 4], body: &[u8]) -> io::Result<()> {
    use std::io::Write;
    use std::sync::Mutex;
    // One at a time, or two saves of the same drive would mix in one file.
    static TURN: Mutex<()> = Mutex::new(());
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    // Swap in the finished file so a crash can't leave a broken one behind.
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let save = || {
        let mut f = std::fs::File::create(&temp)?;
        f.write_all(magic)?;
        f.write_all(&crc32fast::hash(body).to_le_bytes())?;
        f.write_all(body)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&temp, path)
    };
    save().inspect_err(|_| {
        // Half a file helps nobody, least of all on a full drive.
        let _ = std::fs::remove_file(&temp);
    })
}

/// Splits a file into its kind and its contents, if it is undamaged.
fn check(data: &[u8]) -> Option<(&[u8; 4], &[u8])> {
    let (head, body) = data.split_at_checked(8)?;
    let whole = crc32fast::hash(body).to_le_bytes() == head[4..];
    whole.then(|| (head[..4].try_into().unwrap(), body))
}

pub fn load(path: &Path) -> io::Result<(ScanInfo, Tree)> {
    let data = std::fs::read(path)?;
    parse(&data).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "saved scan is damaged"))
}

fn parse(data: &[u8]) -> Option<(ScanInfo, Tree)> {
    let (magic, body) = check(data)?;
    let (latest, dated) = (magic == MAGIC, magic != OLDEST);
    if ![MAGIC, DATED, OLDEST].contains(&magic) {
        return None;
    }
    let mut r = Reader(body);
    let n = r.u32()? as usize;
    let mut info = ScanInfo {
        volume_id: String::from_utf8(r.take(n)?.to_vec()).ok()?,
        scanned_at: r.i64()?,
        took_ms: r.u64()?,
        used: r.u64()?,
        ..ScanInfo::default()
    };
    (info.full_at, info.mark) = if latest {
        (r.i64()?, r.mark()?)
    } else {
        (info.scanned_at, Mark::default())
    };
    let root = r.wide()?;
    let names = r.wide()?;
    let name_ok = |n: Name| n.start as usize + n.len as usize <= names.len();

    let count = r.u32()? as usize;
    let mut dirs = Vec::with_capacity(count.min(body.len() / 50));
    for i in 0..count {
        let d = Dir {
            name: Name {
                start: r.u32()?,
                len: r.u16()?,
            },
            parent: r.u32()?,
            flags: r.take(1)?[0],
            file_id: r.u64()?,
            own_bytes: r.u64()?,
            own_files: r.u32()?,
            shared_bytes: r.u64()?,
            own_waste: r.u64()?,
            own_newest: r.i64()?,
            ..Dir::default()
        };
        let parent_ok = if i == 0 {
            d.parent == NO_PARENT
        } else {
            (d.parent as usize) < i
        };
        if !parent_ok || !name_ok(d.name) {
            return None;
        }
        dirs.push(d);
    }
    let list = |r: &mut Reader| {
        let count = r.u32()? as usize;
        let mut files = Vec::with_capacity(count.min(body.len() / 26));
        for _ in 0..count {
            let f = BigFile {
                id: if latest { r.u64()? } else { 0 },
                name: Name {
                    start: r.u32()?,
                    len: r.u16()?,
                },
                parent: r.u32()?,
                bytes: r.u64()?,
                modified: r.i64()?,
                created: if dated { r.i64()? } else { 0 },
            };
            if f.parent as usize >= dirs.len() || !name_ok(f.name) {
                return None;
            }
            files.push(f);
        }
        Some(files)
    };
    let files = list(&mut r)?;
    let mut linked = Linked::default();
    if latest {
        linked.files = list(&mut r)?;
        for _ in 0..r.u32()? {
            let name = (r.u64()?, r.u32()?, r.u64()?);
            if name.1 as usize >= dirs.len() {
                return None;
            }
            linked.names.push(name);
        }
    }
    if dirs.is_empty() || !r.0.is_empty() {
        return None;
    }
    Some((info, Tree::new(root, dirs, files, names, linked)))
}

fn put(b: &mut Vec<u8>, v: &[u8]) {
    b.extend_from_slice(v);
}

fn put_wide(b: &mut Vec<u8>, v: &[u16]) {
    put(b, &(v.len() as u32).to_le_bytes());
    for c in v {
        put(b, &c.to_le_bytes());
    }
}

fn put_mark(b: &mut Vec<u8>, m: Mark) {
    put(b, &m.log.to_le_bytes());
    put(b, &m.at.to_le_bytes());
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (a, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(a)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }
    fn i64(&mut self) -> Option<i64> {
        self.u64().map(|v| v as i64)
    }
    fn mark(&mut self) -> Option<Mark> {
        Some(Mark {
            log: self.u64()?,
            at: self.i64()?,
        })
    }
    fn wide(&mut self) -> Option<Vec<u16>> {
        let n = self.u32()? as usize;
        let raw = self.take(n.checked_mul(2)?)?;
        Some(
            raw.as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_le_bytes(*c))
                .collect(),
        )
    }
}
