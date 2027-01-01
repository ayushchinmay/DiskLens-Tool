//! Reading an NTFS drive's file table. Windows lets only an administrator do
//! that on a real drive, so these build a small drive of their own. The last
//! two check what a refresh makes of the result, on the real temp folder.

use disklens_core::journal::{Journal, Trail};
use disklens_core::table::{self, TableError};
use disklens_core::tree::{LINK, NO_ACCESS, WHOLE};
use disklens_core::{refresh, scan, win, Progress, ScanOptions, Tree};
use std::collections::BTreeMap;
use std::fs;
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};

const MB: u64 = 1 << 20;
const RECORD: usize = 1024;
const CLUSTER: usize = 4096;
/// Where the two parts of the table are, in clusters, and how many each has.
const PARTS: [(usize, usize); 2] = [(4, 5), (40, 12)];

const ABOUT: u32 = 0x10;
const LIST: u32 = 0x20;
const NAME: u32 = 0x30;
const DATA: u32 = 0x80;
const REPARSE: u32 = 0xC0;

/// What lives in the entry itself.
fn small(kind: u32, name: &str, value: &[u8]) -> Vec<u8> {
    let text: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let at = (24 + text.len()).next_multiple_of(8);
    let mut a = vec![0u8; (at + value.len()).next_multiple_of(8)];
    let len = a.len() as u32;
    a[..4].copy_from_slice(&kind.to_le_bytes());
    a[4..8].copy_from_slice(&len.to_le_bytes());
    a[9] = (text.len() / 2) as u8;
    a[10] = 24;
    a[16..20].copy_from_slice(&(value.len() as u32).to_le_bytes());
    a[20] = at as u8;
    a[24..24 + text.len()].copy_from_slice(&text);
    a[at..at + value.len()].copy_from_slice(value);
    a
}

/// What lies elsewhere: blocks `from` on, room set aside, length, and for
/// shrunken files the room really used.
fn large(name: &str, from: u64, room: u64, len: u64, used: Option<u64>, runs: &[u8]) -> Vec<u8> {
    let text: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let at = (72 + text.len()).next_multiple_of(8);
    let mut a = vec![0u8; (at + runs.len() + 1).next_multiple_of(8)];
    let size = a.len() as u32;
    a[..4].copy_from_slice(&DATA.to_le_bytes());
    a[4..8].copy_from_slice(&size.to_le_bytes());
    a[8] = 1;
    a[9] = (text.len() / 2) as u8;
    a[10] = 72;
    a[12..14].copy_from_slice(&(if used.is_some() { 0x8000u16 } else { 0 }).to_le_bytes());
    a[16..24].copy_from_slice(&from.to_le_bytes());
    a[32] = at as u8;
    for (i, v) in [room, len, len, used.unwrap_or(0)].into_iter().enumerate() {
        a[40 + i * 8..48 + i * 8].copy_from_slice(&v.to_le_bytes());
    }
    a[72..72 + text.len()].copy_from_slice(&text);
    a[at..at + runs.len()].copy_from_slice(runs);
    a
}

fn about(attributes: u32, modified: i64) -> Vec<u8> {
    let mut v = [0u8; 48];
    v[..8].copy_from_slice(&7i64.to_le_bytes());
    v[8..16].copy_from_slice(&modified.to_le_bytes());
    v[32..36].copy_from_slice(&attributes.to_le_bytes());
    small(ABOUT, "", &v)
}

/// `space` 2 is a short name for old programs, which doesn't count.
fn named(up: u64, name: &str, space: u8, tag: u32) -> Vec<u8> {
    let text: Vec<u16> = name.encode_utf16().collect();
    let mut v = vec![0u8; 66];
    v[..8].copy_from_slice(&up.to_le_bytes());
    v[60..64].copy_from_slice(&tag.to_le_bytes());
    (v[64], v[65]) = (text.len() as u8, space);
    v.extend(text.into_iter().flat_map(u16::to_le_bytes));
    small(NAME, "", &v)
}

const fn id(number: u64, uses: u64) -> u64 {
    uses << 48 | number
}
const TOP: u64 = id(5, 5);
const IN_USE: u16 = 1;
const FOLDER: u16 = 3;

#[derive(Default)]
struct Drive(BTreeMap<u64, Vec<u8>>);
impl Drive {
    fn put(&mut self, at: u64, flags: u16, main: u64, attributes: &[Vec<u8>]) {
        let mut r = vec![0u8; RECORD];
        r[..4].copy_from_slice(b"FILE");
        (r[4], r[6]) = (0x30, 3);
        r[0x10..0x12].copy_from_slice(&((at >> 48) as u16).to_le_bytes());
        r[0x14] = 0x38;
        r[0x16..0x18].copy_from_slice(&flags.to_le_bytes());
        r[0x20..0x28].copy_from_slice(&main.to_le_bytes());
        let all = [attributes.concat(), u32::MAX.to_le_bytes().to_vec()].concat();
        r[0x38..0x38 + all.len()].copy_from_slice(&all);
        r[0x18..0x1C].copy_from_slice(&(0x38 + all.len() as u32 + 4).to_le_bytes());
        // The check marks at the end of every 512 bytes.
        let mark = [0xAB, 0xCD];
        r[0x30..0x32].copy_from_slice(&mark);
        for (n, end) in [510, 1022].into_iter().enumerate() {
            let real = [r[end], r[end + 1]];
            r[0x32 + n * 2..0x34 + n * 2].copy_from_slice(&real);
            r[end..end + 2].copy_from_slice(&mark);
        }
        self.0.insert(at & 0xFFFF_FFFF_FFFF, r);
    }

    fn image(&self) -> Vec<u8> {
        let clusters = 64;
        let mut all = vec![0u8; clusters * CLUSTER];
        all[3..11].copy_from_slice(b"NTFS    ");
        all[11..13].copy_from_slice(&512u16.to_le_bytes());
        all[13] = (CLUSTER / 512) as u8;
        all[0x28..0x30].copy_from_slice(&((clusters * CLUSTER / 512) as u64).to_le_bytes());
        all[0x30..0x38].copy_from_slice(&(PARTS[0].0 as u64).to_le_bytes());
        all[0x40] = -10i8 as u8;
        for (&n, r) in &self.0 {
            let at = n as usize * RECORD;
            let first = PARTS[0].1 * CLUSTER;
            let place = match at.checked_sub(first) {
                None => PARTS[0].0 * CLUSTER + at,
                Some(more) => PARTS[1].0 * CLUSTER + more,
            };
            all[place..place + RECORD].copy_from_slice(r);
        }
        all
    }
}

/// A file kept away, with everything a drive could come up with in it.
fn sample() -> Drive {
    let mut d = Drive::default();
    // The table is in two parts, and its second part is described elsewhere.
    let size = ((PARTS[0].1 + PARTS[1].1) * CLUSTER) as u64;
    let first = PARTS[0].1 as u64;
    let mut list = vec![0u8; 32];
    list[..4].copy_from_slice(&DATA.to_le_bytes());
    list[4] = 32;
    list[8..16].copy_from_slice(&first.to_le_bytes());
    list[16..24].copy_from_slice(&id(15, 1).to_le_bytes());
    let runs = |p: (usize, usize)| vec![0x11, p.1 as u8, p.0 as u8, 0];
    let start = large("", 0, size, size, None, &runs(PARTS[0]));
    d.put(id(0, 1), IN_USE, 0, &[small(LIST, "", &list), start]);
    let rest = large("", first, 0, 0, None, &runs(PARTS[1]));
    d.put(id(15, 1), IN_USE, id(0, 1), &[rest]);

    let folder = |up, name: &str| vec![about(0, 1), named(up, name, 1, 0)];
    d.put(TOP, FOLDER, 0, &folder(TOP, "."));
    d.put(id(11, 11), FOLDER, 0, &folder(TOP, "$Extend"));
    d.put(
        id(24, 1),
        IN_USE,
        0,
        &[about(0, 1), named(id(11, 11), "$UsnJrnl", 1, 0)],
    );

    d.put(id(30, 2), FOLDER, 0, &folder(TOP, "one"));
    d.put(id(31, 3), FOLDER, 0, &folder(id(30, 2), "two"));
    let file = |up, name: &str, data: Vec<u8>| vec![about(0x20, 50), named(up, name, 1, 0), data];
    d.put(
        id(32, 1),
        IN_USE,
        0,
        &file(id(31, 3), "tiny", small(DATA, "", &[1; 13])),
    );
    d.put(
        id(33, 1),
        IN_USE,
        0,
        &file(
            id(31, 3),
            "big",
            large("", 0, 3 * MB, 3 * MB - 9, None, &[]),
        ),
    );
    // Two names and a short one, in two folders.
    let two = [
        about(0x20, 60),
        named(id(30, 2), "a long name.bin", 1, 0),
        named(id(30, 2), "ALONGN~1.BIN", 2, 0),
        named(id(31, 3), "other.bin", 0, 0),
        large("", 0, 2 * MB, 2 * MB, None, &[]),
    ];
    d.put(id(34, 1), IN_USE, 0, &two);
    // Shrunk by Windows: the real contents have a name of their own.
    let packed = [
        about(0x20, 1),
        named(TOP, "packed.dll", 3, 0),
        large("", 0, 0, 9 * MB, Some(0), &[]),
        large("WofCompressedData", 0, 2 * MB, 2 * MB - 5, None, &[]),
    ];
    d.put(id(35, 1), IN_USE, 0, &packed);
    // Mostly holes, a download that is not here, and another stream.
    let holes = large("", 0, 8 * MB, 8 * MB, Some(65536), &[]);
    d.put(
        id(36, 1),
        IN_USE,
        0,
        &[about(0x220, 1), named(TOP, "holes", 1, 0), holes],
    );
    let cloud = large("", 0, 8 * MB, 8 * MB, Some(0), &[]);
    d.put(
        id(37, 1),
        IN_USE,
        0,
        &[about(0x200, 1), named(TOP, "cloud", 1, 0), cloud],
    );
    let stream = large("extra", 0, 5 * MB, 5 * MB, None, &[]);
    d.put(
        id(38, 1),
        IN_USE,
        0,
        &[
            about(0x20, 1),
            named(TOP, "stream", 1, 0),
            small(DATA, "", b""),
            stream,
        ],
    );
    // A junction, and a OneDrive folder, which is a real one.
    let junction = [about(0x400, 1), named(TOP, "junction", 1, 0xA000_0003)];
    d.put(id(39, 1), FOLDER, 0, &junction);
    let onedrive = [
        about(0x400, 1),
        named(TOP, "OneDrive", 1, 0),
        small(REPARSE, "", &0x9000_001Au32.to_le_bytes()),
    ];
    d.put(id(40, 1), FOLDER, 0, &onedrive);
    d.put(
        id(41, 1),
        IN_USE,
        0,
        &file(id(40, 1), "notes", large("", 0, 4096, 10, None, &[])),
    );
    // More to say than one entry holds: the second knows name and size.
    let more = [
        named(id(31, 3), "spread", 1, 0),
        large("", 0, 4 * MB, 4 * MB, None, &[]),
    ];
    d.put(
        id(42, 9),
        IN_USE,
        0,
        &[about(0x20, 70), small(LIST, "", &[0; 32])],
    );
    d.put(id(43, 1), IN_USE, id(42, 9), &more);
    // Deleted, left over from a folder whose place was reused, and half written.
    d.put(
        id(44, 1),
        0,
        0,
        &file(TOP, "deleted", large("", 0, MB, MB, None, &[])),
    );
    d.put(
        id(45, 1),
        IN_USE,
        0,
        &file(id(31, 2), "orphan", large("", 0, MB, MB, None, &[])),
    );
    d.put(
        id(46, 1),
        IN_USE,
        0,
        &file(TOP, "torn", large("", 0, MB, MB, None, &[])),
    );
    d.0.get_mut(&46).unwrap()[1022] ^= 1;
    d
}

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("disklens-table-{}-{name}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Temp(p)
    }
    fn scan(&self) -> Tree {
        let root = self.0.to_str().unwrap();
        scan(root, &ScanOptions::default(), &Progress::default()).unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(format!("\\\\?\\{}", self.0.display()));
    }
}

fn read(image: &Path, threads: usize) -> Result<Tree, TableError> {
    table::read(
        "X:\\",
        &|| fs::File::open(image),
        threads,
        &Progress::default(),
    )
}

/// Every folder: bytes here, counted elsewhere, files and flags.
fn folders(t: &Tree) -> BTreeMap<String, (u64, u64, u32, u8)> {
    let one = |i| {
        let d = &t.dirs[i as usize];
        (
            t.path_text(i),
            (d.own_bytes, d.shared_bytes, d.own_files, d.flags),
        )
    };
    (0..t.dirs.len() as u32).map(one).collect()
}

#[test]
fn says_what_a_normal_scan_would() {
    let temp = Temp::new("sample");
    let image = temp.0.join("drive.img");
    fs::write(&image, sample().image()).unwrap();
    for threads in [1, 4] {
        let t = read(&image, threads).unwrap();
        let want = [
            // packed, holes, cloud and stream
            ("X:\\", (2 * MB + 65536, 0, 4, WHOLE)),
            ("X:\\one", (2 * MB, 0, 1, 0)),
            ("X:\\one\\two", (16 + 3 * MB + 4 * MB, 2 * MB, 4, 0)),
            ("X:\\junction", (0, 0, 0, LINK)),
            ("X:\\OneDrive", (4096, 0, 1, 0)),
        ];
        let want: BTreeMap<_, _> = want.map(|(p, w)| (p.to_string(), w)).into();
        assert_eq!(folders(&t), want);
        let mut big: Vec<_> = t
            .files
            .iter()
            .map(|f| (t.name_text(f.name), f.bytes))
            .collect();
        big.sort();
        let names = ["a long name.bin", "big", "packed.dll", "spread"];
        let sizes = [2 * MB, 3 * MB, 2 * MB, 4 * MB];
        assert_eq!(
            big,
            names
                .map(String::from)
                .into_iter()
                .zip(sizes)
                .collect::<Vec<_>>()
        );
        let two = t.find(&["one", "two"]).unwrap() as usize;
        assert_eq!((t.dirs[two].file_id, t.dirs[two].newest), (id(31, 3), 70));
        assert_eq!(t.dirs[two].own_waste, 9 + 3);
        assert_eq!(t.files.iter().map(|f| f.created).max(), Some(7));
    }
}

#[test]
fn damage_is_noticed_or_left_out_but_never_crashes_it() {
    let temp = Temp::new("damage");
    let image = temp.0.join("drive.img");
    let good = sample().image();
    // Only bytes that mean something, or nearly every try would do nothing.
    let used: Vec<usize> = (0..good.len()).filter(|&i| good[i] != 0).collect();
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    fs::write(&image, &good).unwrap();
    // Opened once: virus scanners look at a changed file at every opening.
    let file = fs::File::options()
        .read(true)
        .write(true)
        .open(&image)
        .unwrap();
    let again = || table::read("X:\\", &|| file.try_clone(), 1, &Progress::default());
    let mut refused = 0;
    for _ in 0..1500 {
        let mut spoiled = Vec::new();
        for _ in 0..1 + random(4) {
            let at = (used[random(used.len())] + random(3)).min(good.len() - 1);
            let b = [0, 1, 0x7F, 0xFF, random(256) as u8][random(5)];
            file.seek_write(&[b], at as u64).unwrap();
            spoiled.push(at);
        }
        refused += again().is_err() as u32;
        for at in spoiled {
            file.seek_write(&good[at..at + 1], at as u64).unwrap();
        }
    }
    assert!(refused > 10, "{refused}");

    fs::write(&image, &good[..20_000]).unwrap();
    assert!(matches!(read(&image, 2), Err(TableError::Io(_))));
    fs::write(&image, vec![0u8; 20_000]).unwrap();
    assert!(matches!(read(&image, 2), Err(TableError::NotNtfs)));
}

#[test]
fn stops_when_asked() {
    let temp = Temp::new("stop");
    let image = temp.0.join("drive.img");
    fs::write(&image, sample().image()).unwrap();
    let p = Progress::default();
    p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let got = table::read("X:\\", &|| fs::File::open(&image), 2, &p);
    assert!(matches!(got, Err(TableError::Cancelled)));
}

fn sizes(t: &Tree) -> BTreeMap<String, (u64, u32)> {
    let one = |i| {
        let d = &t.dirs[i as usize];
        (t.path_text(i), (d.own_bytes, d.own_files))
    };
    (0..t.dirs.len() as u32).map(one).collect()
}

#[test]
fn a_refresh_catches_up_from_an_earlier_moment() {
    let t = Temp::new("since");
    for i in 0..5 {
        fs::create_dir_all(t.0.join(format!("{i}"))).unwrap();
        fs::write(t.0.join(format!("{i}/f")), vec![1; 9000]).unwrap();
    }
    let old = t.scan();
    let moment = win::now();
    fs::write(t.0.join("1/new"), vec![1; 20_000]).unwrap();
    fs::remove_dir_all(t.0.join("2")).unwrap();
    fs::rename(t.0.join("3"), t.0.join("4/moved")).unwrap();
    let log = Journal::open(t.0.to_str().unwrap()).unwrap();
    // A second early, as clocks go in steps.
    let trail = Trail::since(&log, moment - 10_000_000).unwrap();
    let now = refresh(&old, &trail, &ScanOptions::default(), &Progress::default()).unwrap();
    assert_eq!(sizes(&now), sizes(&t.scan()));
    assert!(Trail::since(&log, 1).is_err() || log.first.at == 0);
}

#[test]
fn what_only_an_administrator_saw_is_kept() {
    let t = Temp::new("kept");
    let closed = t.0.join("closed");
    fs::create_dir_all(closed.join("inner")).unwrap();
    fs::write(closed.join("inner/f"), vec![1; 9000]).unwrap();
    fs::write(closed.join("g"), vec![1; 3 << 20]).unwrap();
    let mut old = t.scan();
    let icacls = |args: &[&str]| {
        let path = closed.to_str().unwrap();
        let out = std::process::Command::new("icacls")
            .arg(path)
            .args(args)
            .output();
        assert!(out.unwrap().status.success());
    };
    // Everyone, whatever Windows calls them in this language.
    const ALL: &str = "*S-1-1-0";
    fs::write(t.0.join("outside"), vec![1; 5000]).unwrap();
    fs::write(closed.join("later"), vec![1; 5000]).unwrap();
    icacls(&["/deny", &format!("{ALL}:(RD)")]);

    let again = |old: &Tree| {
        let trail = old.trail.as_ref().unwrap();
        refresh(old, trail, &ScanOptions::default(), &Progress::default()).unwrap()
    };
    let normal = again(&old);
    old.dirs[0].flags |= WHOLE;
    let whole = again(&old);
    let twice = again(&whole);
    icacls(&["/remove:d", ALL]);

    let at = normal.find(&["closed"]).unwrap() as usize;
    assert_eq!(
        (normal.dirs[at].total_bytes, normal.dirs[at].flags),
        (0, NO_ACCESS)
    );
    for now in [whole, twice] {
        let at = now.find(&["closed"]).unwrap();
        let d = &now.dirs[at as usize];
        assert_eq!(
            (d.total_bytes, d.total_files, d.flags),
            (3 * MB + 12288, 2, 0)
        );
        assert_eq!(now.child_files(at).len(), 1);
        assert_eq!(now.dirs[0].total_bytes, 3 * MB + 12288 + 8192);
        assert_eq!(now.dirs[0].flags, WHOLE);
    }
}
