//! A quick refresh must give exactly what a full scan would, whatever happened
//! in between. Needs the temp folder to be on an NTFS drive.

use disklens_core::journal::{Journal, Mark, Trail};
use disklens_core::tree::{DirId, LINK, NO_ACCESS};
use disklens_core::{
    index, refresh, scan, win, Progress, RefreshError, ScanError, ScanOptions, Tree,
};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering::Relaxed;

const MB: usize = 1024 * 1024;

struct Temp(PathBuf);
impl Temp {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("disklens-test-{}-{name}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Temp(p)
    }
    fn scan(&self) -> Tree {
        let root = self.0.to_str().unwrap();
        scan(root, &ScanOptions::default(), &Progress::default()).unwrap()
    }
    fn at(&self, path: &str) -> PathBuf {
        self.0.join(path)
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        // Every item in here was made by the test; links are removed, not followed.
        let _ = fs::remove_dir_all(format!("\\\\?\\{}", self.0.display()));
    }
}

/// Returns the new tree and how many folders had to be read for it.
fn again(old: &Tree) -> (Tree, u64) {
    let p = Progress::default();
    let trail = old.trail.as_ref().expect("temp folder is not on NTFS");
    let t = refresh(old, trail, &ScanOptions::default(), &p).unwrap();
    (t, p.dirs.load(Relaxed))
}

fn run(program: &str, args: &[&str]) {
    let out = Command::new(program).args(args).output().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{program} {args:?}: {said}");
}

fn write(path: impl AsRef<Path>, len: usize) {
    fs::write(path, vec![7u8; len]).unwrap();
}

/// Everything a tree says, by path, so two can be compared whatever order
/// their folders are in.
fn picture(t: &Tree) -> BTreeMap<String, String> {
    let mut all = BTreeMap::new();
    for id in 0..t.dirs.len() as DirId {
        let mut d = t.dirs[id as usize].clone();
        // Where its name and parent are kept is not part of the picture.
        (d.name, d.parent) = Default::default();
        let old = all.insert(t.path_text(id) + "\\", format!("{d:?}"));
        assert!(old.is_none(), "{} is there twice", t.path_text(id));
        let kids = t.child_dirs(id);
        let size = |c: &DirId| t.dirs[*c as usize].total_bytes;
        assert!(kids.is_sorted_by(|a, b| size(a) >= size(b)));
        assert!(kids.iter().all(|&c| c > id), "parents come first");
    }
    for f in &t.files {
        let path = format!("{}\\{}", t.path_text(f.parent), t.name_text(f.name));
        let says = format!("{} {} {} {}", f.id, f.bytes, f.modified, f.created);
        assert!(all.insert(path, says).is_none());
    }
    all
}

#[track_caller]
fn same(quick: &Tree, full: &Tree, when: &str) {
    let (a, b) = (picture(quick), picture(full));
    let wrong: Vec<String> = b
        .iter()
        .filter(|(path, says)| a.get(*path) != Some(says))
        .map(|(path, says)| format!("{path}\n  quick {:?}\n  full  {says:?}", a.get(path)))
        .collect();
    assert!(wrong.is_empty(), "{when}:\n{}", wrong.join("\n"));
    let extra: Vec<_> = a.keys().filter(|k| !b.contains_key(*k)).collect();
    assert!(extra.is_empty(), "{when}: {extra:?} should be gone");
}

#[test]
fn only_changed_folders_are_read() {
    let t = Temp::new("few");
    for i in 0..30 {
        fs::create_dir_all(t.at(&format!("{i}/inner"))).unwrap();
        write(t.at(&format!("{i}/inner/f.bin")), 9000);
    }
    let first = t.scan();
    let (same_again, read) = again(&first);
    same(&same_again, &first, "nothing changed");
    assert_eq!(read, 1, "only the top folder");

    write(t.at("7/inner/f.bin"), 3 * MB);
    write(t.at("9/inner/new.bin"), 5000);
    let (now, read) = again(&first);
    assert_eq!(read, 3);
    assert_eq!(now.dirs[0].total_files, 31);
    same(&now, &t.scan(), "two files changed");
}

#[test]
fn folders_can_move_change_name_and_come_and_go() {
    let t = Temp::new("moves");
    fs::create_dir_all(t.at("a/deep/er")).unwrap();
    fs::create_dir_all(t.at("b")).unwrap();
    write(t.at("a/deep/er/big.bin"), 4 * MB);
    write(t.at("a/one.bin"), 2 * MB);
    let mut tree = t.scan();
    let mut step = |what: &str, most: u64| {
        let (next, read) = again(&tree);
        same(&next, &t.scan(), what);
        assert!(read <= most, "{what} read {read} folders");
        tree = next;
    };
    fs::rename(t.at("a/deep"), t.at("b/moved")).unwrap();
    step("moved elsewhere", 4);
    fs::rename(t.at("b"), t.at("c")).unwrap();
    step("renamed above it", 2);
    fs::create_dir(t.at("new")).unwrap();
    fs::rename(t.at("c"), t.at("new/c")).unwrap();
    step("moved into a new folder", 3);
    fs::create_dir(t.at("new/c/moved/er/lower")).unwrap();
    write(t.at("new/c/moved/er/lower/x.bin"), MB);
    fs::rename(t.at("new/c/moved/er"), t.at("er")).unwrap();
    fs::rename(t.at("new"), t.at("er/lower/new")).unwrap();
    step("turned inside out", 6);
    fs::remove_dir_all(t.at("er/lower")).unwrap();
    step("deleted", 7);
    fs::remove_dir_all(t.at("er")).unwrap();
    fs::create_dir(t.at("er")).unwrap();
    write(t.at("er/fresh.bin"), 3 * MB);
    step("replaced by one with the same name", 3);
}

#[test]
fn folders_that_share_an_id_are_kept_apart() {
    for moved in [false, true] {
        let t = Temp::new(&format!("twins-{moved}"));
        fs::create_dir_all(t.at("a/x/in")).unwrap();
        fs::create_dir(t.at("b")).unwrap();
        write(t.at("a/x/in/f.bin"), 3 * MB);
        write(t.at("a/x/g.bin"), 9000);
        let full = t.scan();
        // As if `x` had been on its way from `a` to `b` during the scan, and
        // was seen in both. The second is emptier, as with a Store app's own
        // copy of AppData, which has the IDs of the real one.
        let mut tree = full.clone();
        let (x, b) = (tree.find(&["a", "x"]).unwrap(), tree.find(&["b"]).unwrap());
        let mut twin = tree.dirs[x as usize].clone();
        (twin.parent, twin.own_bytes, twin.own_files) = (b, 0, 0);
        tree.dirs.push(twin);
        let trail = tree.trail.as_mut().unwrap();
        for name in ["a", "b"] {
            let id = full.find(&[name]).unwrap();
            trail.folders.insert(full.dirs[id as usize].file_id);
        }
        if moved {
            fs::rename(t.at("a/x"), t.at("b/x")).unwrap();
        }
        let now = again(&tree).0;
        if moved {
            // The one seen in `b` had nothing in it, so that is what is kept
            // until something in it changes, or its own change was logged.
            assert!(now.find(&["a", "x"]).is_none());
            assert!(now.find(&["b", "x"]).is_some());
        } else {
            same(&now, &full, "nothing moved");
        }
        // Once the folder itself is named in the log, all is right again.
        let mut tree = now;
        let id = full.dirs[x as usize].file_id;
        tree.trail.as_mut().unwrap().folders.insert(id);
        same(&again(&tree).0, &t.scan(), "reread");
    }
}

#[test]
fn files_with_several_names_still_count_once() {
    let t = Temp::new("names");
    for d in ["WinSxS", "m", "z", "quiet"] {
        fs::create_dir(t.at(d)).unwrap();
    }
    write(t.at("m/f.bin"), 5 * MB);
    write(t.at("quiet/small.bin"), 20_000);
    let mut tree = t.scan();
    let mut step = |what: &str| {
        let next = again(&tree).0;
        same(&next, &t.scan(), what);
        tree = next;
    };
    // The folder that already held the file has to be reread as well.
    fs::hard_link(t.at("quiet/small.bin"), t.at("z/small.bin")).unwrap();
    step("a second name for a file in a quiet folder");
    fs::hard_link(t.at("m/f.bin"), t.at("WinSxS/f.bin")).unwrap();
    fs::hard_link(t.at("m/f.bin"), t.at("z/f.bin")).unwrap();
    fs::hard_link(t.at("m/f.bin"), t.at("m/again.bin")).unwrap();
    step("four names");
    // Nothing is logged for the file, but another folder now comes first.
    fs::rename(t.at("m"), t.at("zz")).unwrap();
    step("the counting folder was renamed");
    fs::remove_file(t.at("z/f.bin")).unwrap();
    step("the counting name was deleted");
    fs::remove_dir_all(t.at("zz")).unwrap();
    step("only the store's copy is left");
    fs::remove_file(t.at("WinSxS/f.bin")).unwrap();
    step("no names left");
}

#[test]
fn a_change_under_one_name_counts_wherever_the_file_is_shown() {
    let t = Temp::new("stale");
    for d in ["a", "b", "c"] {
        fs::create_dir(t.at(d)).unwrap();
    }
    write(t.at("b/f.bin"), 2 * MB);
    for d in ["a", "c"] {
        fs::hard_link(t.at("b/f.bin"), t.at(&format!("{d}/f.bin"))).unwrap();
    }
    let mut tree = t.scan();
    for mb in [6, 1, 9] {
        write(t.at("b/f.bin"), mb * MB);
        tree = again(&tree).0;
        for (t, how) in [(&tree, "quick"), (&t.scan(), "full")] {
            assert_eq!(t.dirs[0].total_bytes, (mb * MB) as u64, "{how}");
            let a = t.find(&["a"]).unwrap();
            assert_eq!(t.dirs[a as usize].own_bytes, (mb * MB) as u64, "{how}");
        }
    }
}

#[test]
fn files_being_written_show_their_real_size() {
    let t = Temp::new("writing");
    fs::create_dir(t.at("logs")).unwrap();
    let mut grow = fs::File::create(t.at("logs/a.log")).unwrap();
    grow.write_all(&vec![1; 2 * MB]).unwrap();
    // Logged as open before the scan started.
    let first = t.scan();
    let size = |t: &Tree| t.dirs[0].total_bytes as usize;
    assert!(size(&first) >= 2 * MB, "{}", size(&first));
    let mut tree = first;
    for n in 2..5 {
        // Windows logs nothing for these, because the file was never closed.
        grow.write_all(&vec![1; 2 * MB]).unwrap();
        tree = again(&tree).0;
        assert!(size(&tree) >= n * 2 * MB, "{} after {n}", size(&tree));
    }
    drop(grow);
    tree = again(&tree).0;
    assert_eq!(size(&tree), 8 * MB);
    same(&tree, &t.scan(), "closed");
    assert!(!tree.trail.unwrap().folders.iter().any(|_| true));
}

#[test]
fn links_and_blocked_folders() {
    let t = Temp::new("odd");
    let outside = Temp::new("odd-outside");
    write(outside.at("big.bin"), 8 * MB);
    fs::create_dir_all(t.at("plain/in")).unwrap();
    write(t.at("plain/in/f.bin"), 2 * MB);
    let plain = t.at("plain");
    let plain = plain.to_str().unwrap();
    let mut tree = t.scan();
    let mut step = |what: &str, flag: u8| {
        let next = again(&tree).0;
        same(&next, &t.scan(), what);
        let id = next.find(&["plain"]).unwrap();
        assert_eq!(next.dirs[id as usize].flags, flag, "{what}");
        tree = next;
    };
    // Everyone (S-1-1-0) is denied listing this one test folder.
    run("icacls", &[plain, "/deny", "*S-1-1-0:(RD)"]);
    step("blocked", NO_ACCESS);
    run("icacls", &[plain, "/remove:d", "*S-1-1-0"]);
    step("open again", 0);
    fs::rename(plain, t.at("kept")).unwrap();
    let away = outside.0.to_str().unwrap();
    run("cmd", &["/c", "mklink", "/J", plain, away]);
    step("became a junction", LINK);
    fs::remove_dir(plain).unwrap();
    fs::rename(t.at("kept"), plain).unwrap();
    step("a folder again", 0);
    let f = t.at("plain/in/f.bin");
    run("compact", &["/c", "/exe:lzx", f.to_str().unwrap()]);
    step("shrunk", 0);
    assert!(tree.dirs[0].total_bytes < MB as u64);
    assert!(outside.at("big.bin").exists());
}

/// Small, repeatable random numbers.
struct Dice(u64);
impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % sides
    }
}

fn names_of(file: &Path) -> usize {
    let path: Vec<u16> = file.to_str().unwrap().encode_utf16().collect();
    let h = win::open_dir(&path).unwrap();
    win::folders_of(&h).unwrap().len()
}

/// Everything below `at`, without going through links.
fn walk(at: &Path, dirs: &mut Vec<PathBuf>, files: &mut Vec<PathBuf>) {
    for e in fs::read_dir(at).unwrap().map(Result::unwrap) {
        let kind = e.file_type().unwrap();
        if kind.is_dir() {
            walk(&e.path(), dirs, files);
            dirs.push(e.path());
        } else if kind.is_file() {
            files.push(e.path());
        }
    }
}

fn shuffle(seed: u64) {
    let t = Temp::new(&format!("dice{seed}"));
    let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let mut held = Vec::new();
    let mut count = 0;
    let mut tree = None;
    for round in 0..14 {
        for _ in 0..1 + dice.roll(40) {
            let (mut dirs, mut files) = (vec![t.0.clone()], Vec::new());
            walk(&t.0, &mut dirs, &mut files);
            let dir = dirs[dice.roll(dirs.len())].clone();
            let other = &dirs[dice.roll(dirs.len())];
            count += 1;
            let new = dir.join(format!("{count}"));
            let file = (!files.is_empty()).then(|| files[dice.roll(files.len().max(1))].clone());
            // Some of these can't be done, such as moving a folder into itself
            // or deleting a file that is held open. That is fine.
            match (dice.roll(16), file) {
                (0..=3, _) => drop(fs::create_dir(new)),
                (4..=6, _) => drop(fs::write(new, vec![3; dice.roll(3 * MB)])),
                // Windows is slow to list changes to files with several names.
                // They have a test of their own.
                (7 | 14, Some(f)) if names_of(&f) != 1 => {}
                (7, Some(f)) => drop(fs::write(f, vec![4; dice.roll(3 * MB)])),
                (8, Some(f)) => drop(fs::remove_file(f)),
                (9, Some(f)) => drop(fs::rename(f, new)),
                (10 | 11, Some(f)) if held.is_empty() => drop(fs::hard_link(f, new)),
                (12, _) if *other != t.0 => drop(fs::rename(other, new)),
                (13, _) if *other != t.0 && dice.roll(2) == 0 => drop(fs::remove_dir_all(other)),
                (14, Some(f)) => {
                    if let Ok(mut f) = fs::OpenOptions::new().append(true).open(f) {
                        f.write_all(&vec![5; dice.roll(MB)]).unwrap();
                        held.push(f);
                    }
                }
                (15, _) if !held.is_empty() => {
                    let n = dice.roll(held.len());
                    let _ = held[n].write_all(&vec![6; dice.roll(MB)]);
                    if dice.roll(2) == 0 {
                        held.remove(n);
                    }
                }
                _ => {}
            }
        }
        // A file held open may be listed differently a moment later, so those
        // rounds only have to succeed. The next ones put any mistake right.
        if round % 2 == 1 {
            held.clear();
        }
        let full = t.scan();
        if let Some(old) = tree {
            let quick = again(&old).0;
            if held.is_empty() {
                same(&quick, &full, &format!("seed {seed}, round {round}"));
            }
            tree = Some(quick);
        } else {
            tree = Some(full);
        }
    }
}

/// Set `DISKLENS_SEEDS` to try more of them than the usual few.
fn shuffles(part: u64) {
    let seeds = std::env::var("DISKLENS_SEEDS").map_or(3, |n| n.parse().unwrap());
    (1..=seeds).for_each(|n| shuffle(n * 3 + part));
}

#[test]
fn random_changes_part_1() {
    shuffles(0);
}
#[test]
fn random_changes_part_2() {
    shuffles(1);
}
#[test]
fn random_changes_part_3() {
    shuffles(2);
}

#[test]
fn a_trail_can_be_followed_saved_and_picked_up_later() {
    let t = Temp::new("trail");
    let data = Temp::new("trail-data");
    fs::create_dir(t.at("a")).unwrap();
    write(t.at("a/f.bin"), 2 * MB);
    write(t.at("g.bin"), 2 * MB);
    fs::hard_link(t.at("g.bin"), t.at("a/g.bin")).unwrap();
    let mut tree = t.scan();
    let mut trail = tree.trail.take().unwrap();
    let info = index::ScanInfo {
        mark: trail.upto,
        full_at: 5,
        ..Default::default()
    };
    let (scan_file, trail_file) = (data.at("x.dlx"), data.at("x.trail"));
    index::save(&scan_file, &info, &tree).unwrap();
    for n in 0..3 {
        fs::create_dir(t.at(&format!("a/{n}"))).unwrap();
        write(t.at(&format!("a/{n}/f.bin")), 2 * MB);
        trail
            .follow(&Journal::open(t.0.to_str().unwrap()).unwrap())
            .unwrap();
        index::save_trail(&trail_file, info.mark, &trail).unwrap();
    }
    write(t.at("a/late.bin"), 2 * MB);

    let (got, back) = index::load(&scan_file).unwrap();
    assert_eq!(got, info);
    let found = index::load_trail(&trail_file, got.mark).unwrap();
    assert_eq!(found, trail);
    let go = |trail: &Trail| refresh(&back, trail, &ScanOptions::default(), &Progress::default());
    same(&go(&found).unwrap(), &t.scan(), "after a restart");

    let mut other = info.mark;
    other.at += 1;
    assert!(
        index::load_trail(&trail_file, other).is_none(),
        "not its scan"
    );
    let good = fs::read(&trail_file).unwrap();
    for at in [0, 5, 20, good.len() - 1] {
        let mut bad = good.clone();
        bad[at] ^= 1;
        fs::write(&trail_file, bad).unwrap();
        assert!(index::load_trail(&trail_file, info.mark).is_none());
    }
    // A log that was started afresh, or has lost the part we need.
    for upto in [
        Mark {
            log: 1,
            ..trail.upto
        },
        Mark {
            at: 1,
            ..trail.upto
        },
        Mark {
            at: i64::MAX,
            ..trail.upto
        },
    ] {
        let bad = Trail {
            upto,
            ..trail.clone()
        };
        assert_eq!(go(&bad).unwrap_err(), RefreshError::LogTooShort);
    }
}

#[test]
fn after_a_clean_up_nothing_is_counted_twice() {
    let t = Temp::new("cleaned");
    for d in ["junk/in", "bin/S-1", "stay"] {
        fs::create_dir_all(t.at(d)).unwrap();
    }
    write(t.at("junk/in/f.bin"), 3 * MB);
    write(t.at("junk/g.bin"), 2 * MB);
    fs::hard_link(t.at("junk/g.bin"), t.at("stay/g.bin")).unwrap();
    let mut tree = t.scan();
    let (junk, bin) = (tree.find(&["junk"]).unwrap(), tree.find(&["bin"]).unwrap());
    // What the app does to its copy when it moves a folder to the bin.
    fs::rename(t.at("junk"), t.at("bin/S-1/$R1")).unwrap();
    tree.forget(&[junk]);
    let recount = tree.credit(bin, 5 * MB as u64);
    tree.trail.as_mut().unwrap().folders.insert(recount);
    let now = again(&tree).0;
    same(&now, &t.scan(), "moved to the bin");
}

#[test]
fn never_loses_a_folder_that_is_still_there() {
    let (t, elsewhere) = (Temp::new("astray"), Temp::new("astray-other"));
    fs::create_dir_all(t.at("big")).unwrap();
    write(t.at("big\\file.bin"), 12 * MB);
    let mut old = t.scan();
    let go = |old: &Tree| {
        let trail = old.trail.as_ref().unwrap();
        refresh(old, trail, &ScanOptions::default(), &Progress::default())
    };
    assert_eq!(go(&old).unwrap().dirs[0].total_bytes, 12 * MB as u64);
    // As if the last scan had seen another folder in this place.
    let big = old.find(&["big"]).unwrap() as usize;
    let other = win::open_dir(&win::wide(elsewhere.0.to_str().unwrap()))
        .ok()
        .unwrap();
    old.dirs[big].file_id = win::id_of(&other).unwrap();
    assert_eq!(go(&old).unwrap_err(), RefreshError::Astray);
    // That one is really gone, so there is nothing to miss.
    drop(other);
    drop(elsewhere);
    assert_eq!(go(&old).unwrap().dirs[0].total_bytes, 12 * MB as u64);
}

#[test]
fn stops_when_asked_and_notices_a_missing_folder() {
    let t = Temp::new("stop");
    fs::create_dir(t.at("a")).unwrap();
    let tree = t.scan();
    let trail = tree.trail.as_ref().unwrap();
    let p = Progress::default();
    p.cancel.store(true, Relaxed);
    let o = ScanOptions::default();
    let stopped = refresh(&tree, trail, &o, &p).unwrap_err();
    assert_eq!(stopped, RefreshError::Scan(ScanError::Cancelled));
    fs::remove_dir_all(&t.0).unwrap();
    let gone = refresh(&tree, trail, &o, &Progress::default()).unwrap_err();
    assert_eq!(gone, RefreshError::Scan(ScanError::CannotOpen));
}
