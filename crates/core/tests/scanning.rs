//! Scans throwaway folders built to trip up disk tools.

use disklens_core::journal::Mark;
use disklens_core::tree::{LINK, NO_ACCESS};
use disklens_core::{
    history::History, index, list_folder, scan, Progress, ScanError, ScanOptions, Tree,
};
use std::fs;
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
        scan(
            self.0.to_str().unwrap(),
            &ScanOptions::default(),
            &Progress::default(),
        )
        .unwrap()
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        // Every item in here was made by the test; links are removed, not followed.
        let long = format!("\\\\?\\{}", self.0.display());
        let _ = fs::remove_dir_all(long);
    }
}

/// Data that Windows can't shrink, so sizes are predictable.
fn noise(len: usize) -> Vec<u8> {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn write(path: impl AsRef<Path>, len: usize) {
    fs::write(path, noise(len)).unwrap();
}

fn run(program: &str, args: &[&str]) {
    let out = Command::new(program).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&out.stdout)
    );
}

fn bytes(t: &Tree, parts: &[&str]) -> u64 {
    t.dirs[t.find(parts).unwrap() as usize].total_bytes
}

#[test]
fn adds_up_nested_folders() {
    let t = Temp::new("nested");
    fs::create_dir_all(t.0.join("a/b/c")).unwrap();
    fs::create_dir(t.0.join("empty")).unwrap();
    write(t.0.join("top.bin"), 2 * MB);
    write(t.0.join("a/one.bin"), 3 * MB);
    write(t.0.join("a/b/c/deep.bin"), 4 * MB);
    write(t.0.join("a/b/small.bin"), 64 * 1024);
    let tree = t.scan();
    assert_eq!(tree.dirs[0].total_bytes, (9 * MB + 64 * 1024) as u64);
    assert_eq!(tree.dirs[0].total_files, 4);
    assert_eq!(bytes(&tree, &["a"]), (7 * MB + 64 * 1024) as u64);
    assert_eq!(bytes(&tree, &["empty"]), 0);
    assert_eq!(
        tree.files.len(),
        3,
        "only files of 1 MB or more are kept one by one"
    );
    let first = tree.child_dirs(0)[0];
    assert_eq!(
        tree.name_text(tree.dirs[first as usize].name),
        "a",
        "biggest first"
    );
    assert_eq!(tree.path_text(first), t.0.join("a").to_str().unwrap());
}

#[test]
fn hard_links_count_once_and_always_in_the_same_place() {
    let t = Temp::new("hardlink");
    for d in ["WinSxS", "used", "zzz"] {
        fs::create_dir(t.0.join(d)).unwrap();
    }
    write(t.0.join("WinSxS/f.bin"), 5 * MB);
    fs::hard_link(t.0.join("WinSxS/f.bin"), t.0.join("used/f.bin")).unwrap();
    fs::hard_link(t.0.join("WinSxS/f.bin"), t.0.join("zzz/f.bin")).unwrap();
    fs::hard_link(t.0.join("WinSxS/f.bin"), t.0.join("used/again.bin")).unwrap();
    for _ in 0..10 {
        let tree = t.scan();
        assert_eq!(tree.dirs[0].total_bytes, 5 * MB as u64);
        assert_eq!(bytes(&tree, &["used"]), 5 * MB as u64);
        assert_eq!(bytes(&tree, &["WinSxS"]), 0);
        assert_eq!(tree.files.len(), 1);
        let extra: u64 = tree.dirs.iter().map(|d| d.shared_bytes).sum();
        assert_eq!(extra, 15 * MB as u64);
    }
}

#[test]
fn junctions_are_shown_but_never_entered() {
    let t = Temp::new("junction");
    let outside = Temp::new("junction-target");
    write(outside.0.join("big.bin"), 8 * MB);
    fs::create_dir(t.0.join("real")).unwrap();
    write(t.0.join("real/x.bin"), 2 * MB);
    let to = |link: &str, target: &Path| {
        let link = t.0.join(link);
        run(
            "cmd",
            &[
                "/c",
                "mklink",
                "/J",
                link.to_str().unwrap(),
                target.to_str().unwrap(),
            ],
        );
    };
    to("away", &outside.0);
    to("loop", &t.0);
    let tree = t.scan();
    assert_eq!(tree.dirs[0].total_bytes, 2 * MB as u64);
    for l in ["away", "loop"] {
        let id = tree.find(&[l]).unwrap();
        assert_eq!(tree.dirs[id as usize].flags & LINK, LINK);
        assert!(tree.child_dirs(id).is_empty());
    }
    fs::remove_dir(t.0.join("away")).unwrap();
    fs::remove_dir(t.0.join("loop")).unwrap();
    assert!(outside.0.join("big.bin").exists());
}

#[test]
fn sparse_and_compressed_files_use_their_real_size() {
    let t = Temp::new("sparse");
    let sparse = t.0.join("sparse.bin");
    write(&sparse, MB);
    run("fsutil", &["sparse", "setflag", sparse.to_str().unwrap()]);
    fs::OpenOptions::new()
        .write(true)
        .open(&sparse)
        .unwrap()
        .set_len(500 * MB as u64)
        .unwrap();
    for (name, args) in [
        ("ntfs.txt", vec!["/c"]),
        ("wof.txt", vec!["/c", "/exe:lzx"]),
    ] {
        let f = t.0.join(name);
        fs::write(&f, vec![b'a'; 16 * MB]).unwrap();
        let mut a = args.clone();
        a.push(f.to_str().unwrap());
        run("compact", &a);
    }
    let path: Vec<u16> = t.0.to_str().unwrap().encode_utf16().collect();
    for e in list_folder(&path).unwrap() {
        let real = disklens_core::win::exact_size(&disklens_core::win::join(
            &path,
            &disklens_core::win::wide(&e.name),
        ))
        .unwrap();
        assert_eq!(
            e.bytes, real,
            "{} should match what Windows reports",
            e.name
        );
        assert!(e.bytes < 8 * MB as u64, "{} is {} bytes", e.name, e.bytes);
    }
}

#[test]
fn awkward_names_and_very_long_paths() {
    let t = Temp::new("names");
    let mut deep = PathBuf::from(format!("\\\\?\\{}", t.0.display()));
    for i in 0..20 {
        deep.push(format!("{i:02}-a-folder-with-quite-a-long-name"));
    }
    fs::create_dir_all(&deep).unwrap();
    assert!(deep.as_os_str().len() > 600);
    write(deep.join("end.bin"), 2 * MB);
    let odd = PathBuf::from(format!("\\\\?\\{}", t.0.display()));
    for name in ["trailing dot.", "trailing space ", "日本語 📁", "nul"] {
        fs::create_dir(odd.join(name)).unwrap();
        write(odd.join(name).join("f.bin"), MB);
    }
    let tree = t.scan();
    assert_eq!(tree.dirs[0].total_bytes, 6 * MB as u64);
    assert_eq!(tree.unreadable(), 0);
    assert_eq!(bytes(&tree, &["日本語 📁"]), MB as u64);
}

#[test]
fn blocked_folders_are_reported_and_open_files_still_count() {
    use std::os::windows::fs::OpenOptionsExt;
    let t = Temp::new("blocked");
    let blocked = t.0.join("blocked");
    fs::create_dir(&blocked).unwrap();
    write(blocked.join("hidden.bin"), 2 * MB);
    write(t.0.join("locked.bin"), 3 * MB);
    let b = blocked.to_str().unwrap();
    // Everyone (S-1-1-0) is denied listing this one test folder.
    run("icacls", &[b, "/deny", "*S-1-1-0:(RD)"]);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(t.0.join("locked.bin"))
        .unwrap();
    let tree = t.scan();
    drop(held);
    run("icacls", &[b, "/remove:d", "*S-1-1-0"]);
    assert_eq!(tree.unreadable(), 1);
    let id = tree.find(&["blocked"]).unwrap();
    assert_eq!(tree.dirs[id as usize].flags & NO_ACCESS, NO_ACCESS);
    assert_eq!(tree.dirs[0].total_bytes, 3 * MB as u64);
}

#[test]
fn stops_when_asked_and_reports_a_missing_folder() {
    let t = Temp::new("cancel");
    fs::create_dir(t.0.join("a")).unwrap();
    let p = Progress::default();
    p.cancel.store(true, Relaxed);
    let o = ScanOptions::default();
    assert_eq!(
        scan(t.0.to_str().unwrap(), &o, &p).unwrap_err(),
        ScanError::Cancelled
    );
    let missing = t.0.join("missing");
    let r = scan(missing.to_str().unwrap(), &o, &Progress::default());
    assert_eq!(r.unwrap_err(), ScanError::CannotOpen);
}

#[test]
fn one_and_many_workers_agree() {
    let t = Temp::new("workers");
    for i in 0..40 {
        for j in 0..10 {
            let d = t.0.join(format!("{i}/{j}"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("f"), vec![1u8; 5000 + i * 700 + j]).unwrap();
        }
    }
    let go = |threads| {
        let o = ScanOptions {
            threads,
            merge_hard_links: true,
        };
        let p = Progress::default();
        let tree = scan(t.0.to_str().unwrap(), &o, &p).unwrap();
        assert_eq!(p.files.load(Relaxed), 400);
        assert_eq!(p.bytes.load(Relaxed), tree.dirs[0].total_bytes);
        let top: u64 = p.top.get().unwrap().iter().map(|t| t.1.load(Relaxed)).sum();
        assert_eq!(top, tree.dirs[0].total_bytes);
        let mut all: Vec<_> = (0..tree.dirs.len() as u32)
            .map(|d| (tree.path(d), tree.dirs[d as usize].total_bytes))
            .collect();
        all.sort();
        all
    };
    let one = go(1);
    assert_eq!(one.len(), 441);
    for n in [2, 8, 16] {
        assert_eq!(one, go(n));
    }
}

#[test]
fn saved_scan_survives_a_round_trip_and_refuses_damage() {
    let t = Temp::new("index");
    let data = Temp::new("index-data");
    fs::create_dir_all(t.0.join("a/b")).unwrap();
    write(t.0.join("a/b/f.bin"), 3 * MB);
    write(t.0.join("a/g.bin"), 20 * 1024);
    let tree = t.scan();
    let info = index::ScanInfo {
        volume_id: "vol".into(),
        scanned_at: 1_700_000_000,
        took_ms: 5,
        used: 9,
        full_at: 1_600_000_000,
        mark: Mark { log: 3, at: 4 },
    };
    let file = data.0.join("x.dlx");
    index::save(&file, &info, &tree).unwrap();
    index::save(&file, &info, &tree).unwrap();
    let (got, back) = index::load(&file).unwrap();
    assert_eq!(got, info);
    assert_eq!(
        (&back.dirs, &back.files, &back.root),
        (&tree.dirs, &tree.files, &tree.root)
    );
    assert_eq!(back.child_dirs(0), tree.child_dirs(0));
    assert!(!data.0.join("x.dlx.tmp").exists());

    let good = fs::read(&file).unwrap();
    for at in [0, 5, 20, good.len() / 2, good.len() - 1] {
        let mut bad = good.clone();
        bad[at] ^= 0x40;
        fs::write(&file, &bad).unwrap();
        assert!(
            index::load(&file).is_err(),
            "changed byte {at} went unnoticed"
        );
    }
    for len in [0, 3, 8, good.len() / 2] {
        fs::write(&file, &good[..len]).unwrap();
        assert!(index::load(&file).is_err());
    }
}

#[test]
fn every_scan_adds_a_snapshot() {
    let t = Temp::new("history");
    let data = Temp::new("history-data");
    fs::create_dir_all(t.0.join("grows/inner")).unwrap();
    fs::create_dir(t.0.join("tiny")).unwrap();
    write(t.0.join("grows/inner/1.bin"), 12 * MB);
    write(t.0.join("tiny/t.bin"), MB);
    let db = data.0.join("history.db");
    let info = |at| index::ScanInfo {
        volume_id: "vol".into(),
        scanned_at: at,
        took_ms: 1,
        used: 7,
        ..Default::default()
    };
    let first = History::open(&db)
        .unwrap()
        .record(&info(100), &t.scan())
        .unwrap();
    write(t.0.join("grows/inner/2.bin"), 15 * MB);
    let mut h = History::open(&db).unwrap();
    let second = h.record(&info(200), &t.scan()).unwrap();
    let times: Vec<_> = h
        .snapshots("vol")
        .unwrap()
        .iter()
        .map(|s| s.taken_at)
        .collect();
    assert_eq!(times, [100, 200]);
    assert!(h.snapshots("other").unwrap().is_empty());
    let size = |snapshot: i64, path: &str| {
        let all = h.sizes(snapshot).unwrap();
        all.iter().find(|s| s.0 == path).map(|s| s.1 / MB as u64)
    };
    assert_eq!(size(first, "\\grows\\inner"), Some(12));
    assert_eq!(size(second, "\\grows\\inner"), Some(27));
    assert_eq!(size(second, ""), Some(28));
    assert_eq!(size(second, "\\tiny"), None);
}

#[test]
fn quick_refreshes_are_thinned_out_and_full_scans_are_not() {
    const HOUR: i64 = 3600;
    const DAY: i64 = 24 * HOUR;
    let t = Temp::new("thin");
    let data = Temp::new("thin-data");
    write(t.0.join("f.bin"), MB);
    let tree = t.scan();
    let mut h = History::open(&data.0.join("history.db")).unwrap();
    let now = 1_800_000_000;
    let mut add = |ago: i64, full: bool| {
        let at = now - ago;
        let info = index::ScanInfo {
            volume_id: "vol".into(),
            scanned_at: at,
            full_at: if full { at } else { 1 },
            ..Default::default()
        };
        h.record(&info, &tree).unwrap();
    };
    // Every 6 hours for 100 days, then every 10 minutes for the last 5 hours.
    add(100 * DAY + 5, false);
    for n in (1..400).rev() {
        add(n * 6 * HOUR, false);
    }
    add(50 * DAY + 60, true);
    add(50 * DAY + 30, true);
    for n in (0..=30).rev() {
        add(n * 600, false);
    }
    h.thin("vol", now).unwrap();
    let left = h.snapshots("vol").unwrap();
    let ago: Vec<i64> = left.iter().map(|s| now - s.taken_at).collect();
    assert_eq!(ago.first(), Some(&(100 * DAY + 5)), "the first one stays");
    assert_eq!(ago.last(), Some(&0), "and the latest");
    for full in [50 * DAY + 60, 50 * DAY + 30] {
        assert!(ago.contains(&full), "full scans stay");
    }
    let between = |from: i64, to: i64| ago.iter().filter(|a| (from..to).contains(*a)).count();
    assert_eq!(between(0, 5 * HOUR), 5, "hourly: {ago:?}");
    assert!((24..=30).contains(&between(3 * DAY, 30 * DAY)), "daily");
    assert!((5..=7).contains(&between(61 * DAY, 100 * DAY)), "weekly");
    let before = left.len();
    h.thin("vol", now).unwrap();
    assert_eq!(h.snapshots("vol").unwrap().len(), before, "settles");
}
