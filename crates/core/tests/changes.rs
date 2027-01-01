//! Changes a small pretend drive between scans and checks what is reported.

use disklens_core::changes::{compare, fresh, Change};
use disklens_core::history::History;
use disklens_core::index::{self, ScanInfo};
use disklens_core::places::Places;
use disklens_core::{scan, Progress, ScanOptions, Tree};
use std::fs;
use std::os::windows::fs::FileTimesExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MB: u64 = 1 << 20;

struct Pc(PathBuf);
impl Pc {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("test-worlds")
            .join(format!("changes-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Pc(dir)
    }
    fn root(&self) -> String {
        format!("{}\\", self.0.to_str().unwrap())
    }
    fn at(&self, rel: &str) -> String {
        format!("{}{rel}", self.root())
    }
    /// A file that takes up this much, made some days ago.
    fn file(&self, rel: &str, mb: u64, days: u64) {
        let path = self.0.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let f = fs::File::create(path).unwrap();
        f.set_len(mb * MB).unwrap();
        let then = SystemTime::now() - Duration::from_secs(days * 86400 + 60);
        // Unpacked files keep an old "modified" date, so that must not matter.
        let times = fs::FileTimes::new()
            .set_created(then)
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000_000));
        f.set_times(times).unwrap();
    }
    fn places(&self) -> Places {
        Places {
            home: self.at("Users\\me"),
            local: self.at("Users\\me\\AppData\\Local"),
            temp: self.at("Users\\me\\AppData\\Local\\Temp"),
            ..Default::default()
        }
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
impl Drop for Pc {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn days_ago(days: u64) -> i64 {
    let then = SystemTime::now() - Duration::from_secs(days * 86400);
    let secs = then.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    (secs + 11_644_473_600) * 10_000_000
}

#[test]
fn new_files_are_found_by_when_they_arrived() {
    let pc = Pc::new("fresh");
    pc.file(
        "Users\\me\\AppData\\Local\\Temp\\claude\\s\\1\\models\\big.gguf",
        300,
        1,
    );
    pc.file(
        "Users\\me\\AppData\\Local\\Temp\\claude\\s\\1\\models\\small.gguf",
        80,
        1,
    );
    pc.file("Users\\me\\AppData\\Local\\Plain\\old.bin", 200, 20);
    pc.file("Users\\me\\AppData\\Local\\Plain\\tiny.bin", 2, 0);
    // One package in many parts is one thing.
    for n in 0..8 {
        pc.file(&format!("Users\\me\\pkgs\\part{n}\\lib.bin"), 60, 0);
    }
    let (tree, root) = (pc.scan(), pc.root());
    let look = |days| fresh(&tree, &root, &pc.places(), days_ago(days)..i64::MAX).unwrap();

    let (total, rows) = look(3);
    assert_eq!(total, (300 + 80 + 2 + 480) * MB);
    let got: Vec<_> = rows
        .iter()
        .map(|r| (r.path.clone(), r.bytes / MB, r.files))
        .collect();
    let models = pc.at("Users\\me\\AppData\\Local\\Temp\\claude\\s\\1\\models");
    assert_eq!(got, [(pc.at("Users\\me\\pkgs"), 480, 8), (models, 380, 2)]);
    assert_eq!(rows[1].biggest, ["big.gguf", "small.gguf"]);

    let (total, rows) = look(1);
    assert_eq!((total / MB, rows.len()), (482, 1));
    assert_eq!(look(30).0 / MB, 1062);
}

#[test]
fn strangers_side_by_side_are_kept_apart() {
    let pc = Pc::new("strangers");
    for app in ["A", "B", "C", "D"] {
        pc.file(&format!("Users\\me\\AppData\\Local\\{app}\\x.bin"), 60, 0);
    }
    let (tree, root) = (pc.scan(), pc.root());
    let (_, rows) = fresh(&tree, &root, &pc.places(), days_ago(1)..i64::MAX).unwrap();
    assert_eq!(rows.len(), 4);
}

fn row<'a>(all: &'a [Change], path: &str) -> &'a Change {
    all.iter()
        .find(|c| c.path == path)
        .unwrap_or_else(|| panic!("no {path} in {all:#?}"))
}

#[test]
fn tells_what_grew_shrank_came_and_went() {
    let pc = Pc::new("compare");
    pc.file("Games\\Big\\data.bin", 400, 9);
    pc.file("Users\\me\\AppData\\Local\\Grows\\db.bin", 100, 9);
    pc.file("Users\\me\\AppData\\Local\\Goes\\x.bin", 150, 9);
    pc.file("Users\\me\\AppData\\Local\\Stays\\x.bin", 150, 9);
    pc.file("Mixed\\inner\\a.bin", 70, 9);
    let (before, root) = (pc.scan(), pc.root());
    let db = pc.0.with_extension("db");
    let mut h = History::open(&db).unwrap();
    let id = h.record(&ScanInfo::default(), &before).unwrap();
    let sizes = h.sizes(id).unwrap();
    drop(h);
    for end in ["db", "db-wal", "db-shm"] {
        let _ = fs::remove_file(pc.0.with_extension(end));
    }
    assert!(compare(&sizes, &before, &root, &pc.places()).is_empty());

    pc.file("Users\\me\\AppData\\Local\\Grows\\db.bin", 260, 9);
    fs::remove_dir_all(pc.0.join("Users\\me\\AppData\\Local\\Goes")).unwrap();
    pc.file("Users\\me\\AppData\\Local\\NEW\\y.bin", 90, 0);
    pc.file("Mixed\\inner\\a.bin", 170, 9);
    pc.file("Mixed\\loose.bin", 55, 0);
    let after = pc.scan();
    let all = compare(&sizes, &after, &root, &pc.places());
    let local = |n: &str| pc.at(&format!("Users\\me\\AppData\\Local\\{n}"));
    let of = |p: &str| {
        let c = row(&all, p);
        let mb = |b: Option<u64>| b.map(|b| b / MB);
        (c.delta / MB as i64, mb(c.before), mb(c.after), c.loose)
    };
    assert_eq!(of(&local("Grows")), (160, Some(100), Some(260), false));
    assert_eq!(of(&local("Goes")), (-150, Some(150), None, false));
    assert_eq!(of(&local("NEW")), (90, None, Some(90), false));
    assert_eq!(
        of(&pc.at("Mixed\\inner")),
        (100, Some(70), Some(170), false)
    );
    assert_eq!(of(&pc.at("Mixed")), (55, Some(70), Some(225), true));
    assert_eq!(all.len(), 5);
    // Everything adds up to the change of the whole drive.
    let net = after.dirs[0].total_bytes as i64 - before.dirs[0].total_bytes as i64;
    assert_eq!(all.iter().map(|c| c.delta).sum::<i64>(), net);
}

#[test]
fn a_saved_scan_keeps_the_dates() {
    let pc = Pc::new("saved");
    pc.file("a\\x.bin", 60, 2);
    let tree = pc.scan();
    let file = pc.0.with_extension("dlx");
    index::save(&file, &ScanInfo::default(), &tree).unwrap();
    let (_, back) = index::load(&file).unwrap();
    assert_eq!(back.files, tree.files);
    assert!(back.files[0].created > days_ago(3) && back.files[0].created < days_ago(2));
    // Scans saved before dates were kept still open, and say they have none.
    let mut b = fs::read(&file).unwrap();
    // Since then: the date, two empty lists of linked files, the file's ID,
    // and three numbers after the sizes at the top.
    b.truncate(b.len() - 16);
    let id = b.len() - 26 - 8;
    b.drain(id..id + 8);
    b.drain(36..60);
    // No volume name, then when it was scanned, for how long, and the space used.
    assert_eq!(&b[8..36], [0; 28]);
    b[..4].copy_from_slice(b"DLX2");
    let sum = crc32fast::hash(&b[8..]).to_le_bytes();
    b[4..8].copy_from_slice(&sum);
    fs::write(&file, b).unwrap();
    let (_, old) = index::load(&file).unwrap();
    let _ = fs::remove_file(&file);
    assert_eq!((old.files.len(), old.files[0].created), (1, 0));
    assert_eq!(fresh(&old, &pc.root(), &pc.places(), 0..i64::MAX), None);
}

#[test]
fn a_stretch_of_time_has_an_end_too() {
    let pc = Pc::new("stretch");
    pc.file("a\\old.bin", 90, 9);
    pc.file("b\\then.bin", 70, 5);
    pc.file("c\\now.bin", 60, 1);
    let (tree, root, places) = (pc.scan(), pc.root(), pc.places());
    let (total, rows) = fresh(&tree, &root, &places, days_ago(7)..days_ago(3)).unwrap();
    assert_eq!((total, rows.len()), (70 * MB, 1));
    assert!(rows[0].path.ends_with("\\b"), "{}", rows[0].path);
    let (total, rows) = fresh(&tree, &root, &places, days_ago(4)..days_ago(3)).unwrap();
    assert_eq!((total, rows.len()), (0, 0));
}

#[test]
fn notes_of_space_in_use_are_kept_and_thinned() {
    const HOUR: i64 = 3600;
    const DAY: i64 = 24 * HOUR;
    let pc = Pc::new("notes");
    let h = History::open(&pc.0.join("history.db")).unwrap();
    let now = 20_000 * DAY;
    // Every ten minutes for three days, and one from long ago on another drive.
    for n in 0..3 * 24 * 6 {
        h.note("C", now - n * 600, 1000 + n as u64).unwrap();
    }
    h.note("D", now - 90 * DAY, 5).unwrap();
    h.note("D", now - 90 * DAY + HOUR, 6).unwrap();
    // The same moment again counts once.
    h.note("C", now, 7).unwrap();
    let all = h.used("C").unwrap();
    assert_eq!((all.len(), *all.last().unwrap()), (432, (now, 7)));
    assert!(all.is_sorted());

    h.thin_notes(now).unwrap();
    let kept = h.used("C").unwrap();
    let old = &kept[..kept.partition_point(|n| n.0 < now - 2 * DAY)];
    assert_eq!(kept.len() - old.len(), 2 * 24 * 6 + 1);
    assert_eq!(old.len(), 24);
    // The last one of each hour.
    assert!(old[..23].iter().all(|n| n.0 % HOUR == 50 * 60), "{old:?}");
    assert_eq!(h.used("D").unwrap(), [(now - 90 * DAY + HOUR, 6)]);
    h.thin_notes(now).unwrap();
    assert_eq!(h.used("C").unwrap(), kept);
}

#[test]
fn says_what_something_is_but_not_the_obvious() {
    use disklens_core::explain::about;
    let pc = Pc::new("about");
    pc.file("Users\\me\\AppData\\Local\\Temp\\x.bin", 2, 1);
    pc.file("Users\\me\\Videos\\trip.mp4", 2, 1);
    pc.file("Users\\me\\Models\\m.gguf", 2, 1);
    pc.file("System Volume Information\\{1}", 3, 1);
    pc.file("stuff\\thing.dat", 2, 1);
    // The folder stands in for a whole drive.
    let (tree, root) = (pc.scan(), "X:\\");
    let places = Places {
        home: "X:\\Users\\me".into(),
        local: "X:\\Users\\me\\AppData\\Local".into(),
        temp: "X:\\Users\\me\\AppData\\Local\\Temp".into(),
        ..Default::default()
    };
    let say = |path: &str| about(&tree, root, &format!("{root}{path}"), &places).unwrap();
    assert!(say("Users").0.starts_with("Everyone's files"));
    assert!(say("Users\\me").0.starts_with("Your own files"));
    assert!(say("Users\\me\\AppData\\Local\\Temp")
        .0
        .contains("Temporary"));
    assert!(say("System Volume Information")
        .0
        .starts_with("Restore points"));
    assert_eq!(say("Users\\me\\Videos\\trip.mp4").0, "A video.");
    assert_eq!(say("Users\\me\\Models\\m.gguf").0, "An AI model.");
    // Nothing worth saying about a plain file.
    assert_eq!(say("stuff\\thing.dat"), (String::new(), String::new()));
}
