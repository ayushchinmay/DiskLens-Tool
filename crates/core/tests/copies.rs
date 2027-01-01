//! Makes files that are the same, or only look it, and checks what is found
//! and what may go. Touches nothing but the folders it makes itself.

use disklens_core::copies::{find, folders, Check, Folder, Twins};
use disklens_core::places::Places;
use disklens_core::recycle::{put_back, Recycler};
use disklens_core::{scan, win, Progress, ScanOptions};
use std::fs;
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering::Relaxed;
use windows_sys::Win32::Storage::FileSystem::*;

/// Long enough to have a middle that is not read at first.
const LONG: usize = 300_000;

struct World(PathBuf);

impl World {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("test-worlds")
            .join(format!("copies-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        World(dir)
    }
    fn at(&self, rel: &str) -> String {
        self.0.join(rel).to_str().unwrap().to_string()
    }
    fn write(&self, rel: &str, bytes: &[u8]) -> String {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        self.at(rel)
    }
    /// Every file in these folders, whatever it is.
    fn look(&self, rel: &[&str]) -> Check {
        let all: Vec<Folder> = rel
            .iter()
            .map(|r| Folder {
                path: self.at(r),
                disk: 0,
                names: fs::read_dir(self.0.join(r))
                    .unwrap()
                    .map(|e| e.unwrap().file_name().into_string().unwrap())
                    .collect(),
                project: false,
            })
            .collect();
        let check = Check::default();
        find(&all, 1, "", &check);
        check
    }
    fn found(&self, rel: &[&str]) -> Vec<Twins> {
        let check = self.look(rel);
        assert_eq!(check.unread.load(Relaxed), 0);
        check.found.into_inner().unwrap()
    }
    fn names(&self, t: &Twins) -> Vec<String> {
        let base = format!("{}\\", self.0.display());
        let mut all: Vec<_> = t
            .files
            .iter()
            .map(|f| f.path.strip_prefix(&base).unwrap().to_string())
            .collect();
        all.sort();
        all
    }
}
impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Bytes that don't repeat, different for every `seed`.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x as u8
        })
        .collect()
}

fn index(t: &Twins, end: &str) -> usize {
    let mut all = t.files.iter();
    all.position(|f| f.path.ends_with(end)).unwrap()
}

/// What happened to each file: where it is in the bin, or why it stayed.
type Went = Vec<(String, Result<String, String>)>;
fn clear(t: &mut Twins, chosen: &[usize]) -> Went {
    let mut out = Went::new();
    let bin = Recycler::new().unwrap();
    t.clear(chosen, &bin, &|| false, |f, r| {
        out.push((f.path.clone(), r))
    });
    out
}

fn times(path: &str) -> FILE_BASIC_INFO {
    let f = touch(path);
    let mut i = FILE_BASIC_INFO::default();
    let size = std::mem::size_of::<FILE_BASIC_INFO>() as u32;
    let to = &mut i as *mut _ as *mut _;
    let ok = unsafe { GetFileInformationByHandleEx(f.as_raw_handle(), FileBasicInfo, to, size) };
    assert!(ok != 0);
    i
}
fn set_times(path: &str, i: &FILE_BASIC_INFO) {
    let f = touch(path);
    let size = std::mem::size_of::<FILE_BASIC_INFO>() as u32;
    let from = i as *const _ as *const _;
    let ok = unsafe { SetFileInformationByHandle(f.as_raw_handle(), FileBasicInfo, from, size) };
    assert!(ok != 0);
}
fn touch(path: &str) -> fs::File {
    fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES)
        .share_mode(7)
        .open(path)
        .unwrap()
}

fn junction(link: &str, to: &str) {
    let made = Command::new("cmd")
        .args(["/c", "mklink", "/J", link, to])
        .output()
        .unwrap();
    assert!(made.status.success());
}

#[test]
fn the_same_contents_are_found_under_any_name() {
    let w = World::new("names");
    let (film, song) = (noise(1, LONG), noise(2, LONG / 2));
    w.write("a\\Holiday.mp4", &film);
    w.write("b\\old backup.bin", &film);
    w.write("b\\Holiday (1).mp4", &film);
    w.write("a\\song.mp3", &song);
    w.write("b\\song.mp3", &song);
    w.write("a\\alone.txt", &noise(3, 5000));
    // Shorter than both ends together.
    w.write("a\\tiny.txt", b"hello");
    w.write("b\\tiny too.txt", b"hello");

    let found = w.found(&["a", "b"]);
    assert_eq!(found.len(), 3);
    // Worth most first.
    assert_eq!(
        w.names(&found[0]),
        ["a\\Holiday.mp4", "b\\Holiday (1).mp4", "b\\old backup.bin"]
    );
    assert_eq!(w.names(&found[1]), ["a\\song.mp3", "b\\song.mp3"]);
    assert_eq!(w.names(&found[2]), ["a\\tiny.txt", "b\\tiny too.txt"]);
    assert_eq!(found[0].length, LONG as u64);
    assert_eq!(found[0].extra(), 2 * found[0].files[0].bytes);
    assert!(found[0].extra() >= 2 * LONG as u64);
}

#[test]
fn the_same_name_and_size_is_not_enough() {
    let w = World::new("lookalike");
    let all = noise(1, LONG);
    w.write("a\\report.pdf", &all);
    for (folder, at) in [("first", 0), ("middle", LONG / 2), ("last", LONG - 1)] {
        let mut other = all.clone();
        other[at] ^= 1;
        w.write(&format!("{folder}\\report.pdf"), &other);
    }
    assert!(w.found(&["a", "first", "middle", "last"]).is_empty());
    // Two that are the same among some that are not.
    w.write("b\\report.pdf", &all);
    let found = w.found(&["a", "b", "first", "middle", "last"]);
    assert_eq!(found.len(), 1);
    assert_eq!(w.names(&found[0]), ["a\\report.pdf", "b\\report.pdf"]);
}

#[test]
fn one_file_with_two_names_is_not_a_copy() {
    let w = World::new("links");
    let one = w.write("a\\one.iso", &noise(1, LONG));
    fs::hard_link(&one, w.at("a\\two.iso")).unwrap();
    assert!(w.found(&["a"]).is_empty());
    // Clearing one of its names would free nothing, so it isn't in a set
    // either when there is a true copy.
    w.write("a\\copy.iso", &noise(1, LONG));
    assert!(w.found(&["a"]).is_empty());

    // The same folder reached a second way.
    w.write("real\\x.iso", &noise(2, LONG));
    junction(&w.at("way"), &w.at("real"));
    assert!(w.found(&["real", "way"]).is_empty());
    fs::remove_dir(w.at("way")).unwrap();

    // Linked after the check: it is no longer a copy of the other.
    let (a, b) = (
        w.write("b\\a.iso", &noise(3, LONG)),
        w.write("b\\b.iso", &noise(3, LONG)),
    );
    let mut found = w.found(&["b"]);
    fs::remove_file(&b).unwrap();
    fs::hard_link(&a, &b).unwrap();
    for n in [0, 1] {
        let went = clear(&mut found[0], &[n]);
        assert!(went[0].1.is_err(), "{went:?}");
    }
    assert!(Path::new(&a).exists() && Path::new(&b).exists());
}

#[test]
fn a_compressed_copy_is_a_copy() {
    let w = World::new("compressed");
    let text = "the same line again and again\r\n".repeat(20_000);
    w.write("a\\log.txt", text.as_bytes());
    let small = w.write("b\\log.txt", text.as_bytes());
    let done = Command::new("compact")
        .args(["/c", &small])
        .output()
        .unwrap();
    assert!(done.status.success());
    let found = w.found(&["a", "b"]);
    assert_eq!(
        found.len(),
        1,
        "they use different space, but hold the same"
    );
    let bytes = |end| found[0].files[index(&found[0], end)].bytes;
    assert!(bytes("b\\log.txt") < bytes("a\\log.txt") / 2);
}

#[test]
fn files_marked_as_away_are_left_alone() {
    let w = World::new("offline");
    for n in ["a", "b", "c"] {
        w.write(&format!("x\\{n}.zip"), &noise(1, LONG));
    }
    let mut found = w.found(&["x"]);
    let c = w.at("x\\c.zip");
    let mut i = times(&c);
    i.FileAttributes |= FILE_ATTRIBUTE_OFFLINE;
    set_times(&c, &i);
    assert_eq!(w.names(&w.found(&["x"])[0]), ["x\\a.zip", "x\\b.zip"]);
    // It went away after the check. It can't go, and nothing can rely on it.
    let names = found[0].clone();
    let n = |e| index(&names, e);
    let went = clear(&mut found[0], &[n("a.zip"), n("b.zip")]);
    assert!(went.iter().all(|x| x.1.is_err()), "{went:?}");
    let went = clear(&mut found[0], &[n("c.zip")]);
    assert!(went[0].1.as_ref().unwrap_err().contains("online"));
}

/// Makes files the way OneDrive does. They show their full size, and reading
/// one makes Windows ask for a download.
#[test]
fn cloud_files_are_never_downloaded() {
    use windows_sys::Win32::Storage::CloudFilters::*;
    let w = World::new("cloud");
    let z = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    // Empty placeholders hold zeros as far as anyone reading them carelessly
    // can tell, so this would look like a copy.
    w.write("cloud\\here.bin", &vec![0; LONG]);
    w.write("local\\zeros.bin", &vec![0; LONG]);
    let root = z(&w.at("cloud"));
    let (name, version, id) = (z("DiskLens test"), z("1"), *b"id");
    unsafe {
        let about = CF_SYNC_REGISTRATION {
            StructSize: std::mem::size_of::<CF_SYNC_REGISTRATION>() as u32,
            ProviderName: name.as_ptr(),
            ProviderVersion: version.as_ptr(),
            ..Default::default()
        };
        let mut rules = CF_SYNC_POLICIES {
            StructSize: std::mem::size_of::<CF_SYNC_POLICIES>() as u32,
            ..Default::default()
        };
        rules.Hydration.Primary = CF_HYDRATION_POLICY_FULL;
        rules.Population.Primary = CF_POPULATION_POLICY_ALWAYS_FULL;
        let hr = CfRegisterSyncRoot(root.as_ptr(), &about, &rules, CF_REGISTER_FLAG_NONE);
        assert!(hr >= 0, "{hr:#x}");
        for file in ["away1.bin", "away2.bin"] {
            let file = z(file);
            let mut p = CF_PLACEHOLDER_CREATE_INFO {
                RelativeFileName: file.as_ptr(),
                FileIdentity: id.as_ptr() as _,
                FileIdentityLength: id.len() as u32,
                Flags: CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC,
                ..Default::default()
            };
            p.FsMetadata.FileSize = LONG as i64;
            p.FsMetadata.BasicInfo.FileAttributes = FILE_ATTRIBUTE_NORMAL;
            let mut made = 0;
            let hr = CfCreatePlaceholders(root.as_ptr(), &mut p, 1, 0, &mut made);
            assert!(hr >= 0 && made == 1, "{hr:#x}");
        }
    }
    let look = || win::look(&win::wide(&w.at("cloud\\away1.bin"))).unwrap();
    let before = look();
    assert_eq!(before.length, LONG as u64);
    let check = w.look(&["cloud", "local"]);
    let after = look();
    let hr = unsafe { CfUnregisterSyncRoot(root.as_ptr()) };
    assert!(hr >= 0, "{hr:#x}");

    assert!(win::is_online_only(before.attributes), "{before:?}");
    assert!(win::is_online_only(after.attributes), "it was downloaded");
    // Passed over, and not merely failed to read.
    assert_eq!(check.unread.load(Relaxed), 0);
    let found = check.found.into_inner().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(w.names(&found[0]), ["cloud\\here.bin", "local\\zeros.bin"]);
}

#[test]
fn a_file_that_changed_stays() {
    let w = World::new("changed");
    for n in ["a", "b", "c"] {
        w.write(&format!("x\\{n}.doc"), &noise(1, LONG));
    }
    let mut found = w.found(&["x"]).remove(0);
    let names = found.clone();
    let n = |e| index(&names, e);

    // Edited, with its old date and size put back. Only the contents tell.
    let a = w.at("x\\a.doc");
    let was = times(&a);
    let mut new = noise(1, LONG);
    new[LONG / 2] ^= 1;
    fs::write(&a, &new).unwrap();
    set_times(&a, &was);
    let went = clear(&mut found, &[n("a.doc")]);
    assert!(went[0].1.as_ref().unwrap_err().contains("changed"));
    assert_eq!(fs::read(&a).unwrap(), new);
    // From here on it is no longer shown as one of them, either.
    assert_eq!(found.here(), [n("b.doc"), n("c.doc")]);

    // Nor does it count as the one that stays.
    fs::remove_file(w.at("x\\c.doc")).unwrap();
    let went = clear(&mut found, &[n("b.doc")]);
    assert!(went[0].1.as_ref().unwrap_err().contains("No other copy"));
    assert!(Path::new(&w.at("x\\b.doc")).exists());

    // A new date alone is no reason to refuse, because it is read again.
    w.write("x\\c.doc", &noise(1, LONG));
    let went = clear(&mut found, &[n("b.doc")]);
    let in_bin = went[0].1.as_ref().unwrap();
    put_back(in_bin, &w.at("x\\b.doc")).unwrap();
}

#[test]
fn one_always_stays() {
    let w = World::new("stays");
    for n in ["a", "b", "c"] {
        w.write(&format!("x\\{n}.doc"), &noise(1, LONG));
    }
    let mut found = w.found(&["x"]).remove(0);
    let names = found.clone();
    let n = |e| index(&names, e);
    let count = || fs::read_dir(w.0.join("x")).unwrap().count();
    let went = clear(&mut found, &[0, 1, 2]);
    assert!(went.len() == 3 && went.iter().all(|x| x.1.is_err()));
    assert_eq!(count(), 3);

    // The one to keep is deleted by hand in the meantime.
    fs::remove_file(w.at("x\\c.doc")).unwrap();
    let went = clear(&mut found, &[n("a.doc"), n("b.doc")]);
    assert!(went.len() == 2 && went.iter().all(|x| x.1.is_err()));
    assert_eq!(count(), 2);

    // Naming one twice, or one that never was, does no harm.
    let went = clear(&mut found, &[n("a.doc"), n("a.doc"), 99]);
    assert_eq!(went.len(), 1);
    assert_eq!(count(), 1);
    put_back(went[0].1.as_ref().unwrap(), &w.at("x\\a.doc")).unwrap();
}

#[test]
fn what_was_cleared_can_come_back_and_go_again() {
    let w = World::new("undo");
    w.write("x\\a.doc", &noise(1, LONG));
    let b = w.write("x\\b.doc", &noise(1, LONG));
    let mut found = w.found(&["x"]).remove(0);
    let b_at = index(&found, "b.doc");
    for _ in 0..2 {
        assert_eq!(found.here().len(), 2);
        let went = clear(&mut found, &[b_at]);
        assert_eq!(went[0].0, b);
        let in_bin = went[0].1.as_ref().unwrap();
        assert!(Path::new(in_bin).exists() && !Path::new(&b).exists());
        assert_eq!(found.here().len(), 1);
        put_back(in_bin, &b).unwrap();
        assert_eq!(fs::read(&b).unwrap(), noise(1, LONG));
    }
}

#[test]
fn files_in_use_and_moved_folders_are_left_alone() {
    let w = World::new("busy");
    let a = w.write("x\\a.doc", &noise(1, LONG));
    let b = w.write("x\\b.doc", &noise(1, LONG));
    let mut found = w.found(&["x"]).remove(0);
    let names = found.clone();
    let n = |e| index(&names, e);
    // Open for writing: whatever it holds now may not be what it will hold.
    for busy in [&a, &b] {
        let held = fs::OpenOptions::new()
            .write(true)
            .share_mode(7)
            .open(busy)
            .unwrap();
        let went = clear(&mut found, &[n("b.doc")]);
        assert!(went[0].1.is_err(), "{went:?}");
        drop(held);
    }
    // Locked while looking: said, and not called a copy.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&a)
        .unwrap();
    let check = w.look(&["x"]);
    assert_eq!(check.unread.load(Relaxed), 1);
    assert!(check.found.into_inner().unwrap().is_empty());
    drop(held);

    // The folder was swapped for a way to another place.
    fs::rename(w.at("x"), w.at("y")).unwrap();
    junction(&w.at("x"), &w.at("y"));
    let went = clear(&mut found, &[n("b.doc")]);
    assert!(went[0].1.is_err(), "{went:?}");
    assert!(Path::new(&w.at("y\\b.doc")).exists());
    fs::remove_dir(w.at("x")).unwrap();
}

#[test]
fn what_an_app_or_project_may_need_is_marked() {
    let w = World::new("needed");
    let (film, model) = (noise(1, 1_200_000), noise(2, 1_300_000));
    for f in [
        "Videos\\a.mp4",
        "code\\game\\intro.mp4",
        "code\\game\\art\\old\\intro.mp4",
        "code\\notes\\b.mp4",
        // Home and Downloads hold much else, whatever lies next to it.
        "home\\c.mp4",
        "home\\Downloads\\d.mp4",
    ] {
        w.write(f, &film);
    }
    w.write("Videos\\x.safetensors", &model);
    w.write("home\\Downloads\\y.GGUF", &model);
    for sign in [
        "code\\game\\.git",
        "code\\notes\\.vscode",
        "home\\.git",
        "home\\Downloads\\venv",
    ] {
        fs::create_dir_all(w.0.join(sign)).unwrap();
    }
    let only = w.0.to_str().unwrap();
    let root = format!("{}\\", &only[..2]);
    let tree = scan(only, &ScanOptions::default(), &Progress::default()).unwrap();
    let tree = tree.hang_below(&root, only);
    let places = Places {
        home: w.at("home"),
        ..Default::default()
    };
    let check = Check::default();
    find(&folders(&tree, &root, 0, &places, &[]), 1, "", &check);
    let found = check.found.into_inner().unwrap();
    let files = || found.iter().flat_map(|t| &t.files);
    assert_eq!(files().count(), 8);
    let mut needed: Vec<_> = files().filter(|f| f.needed).map(|f| &f.path).collect();
    needed.sort();
    let want = [
        "Videos\\x.safetensors",
        "code\\game\\art\\old\\intro.mp4",
        "code\\game\\intro.mp4",
        "home\\Downloads\\y.GGUF",
    ];
    assert_eq!(needed, want.map(|f| w.at(f)).iter().collect::<Vec<_>>());
}

#[test]
fn a_check_near_one_place_reads_nothing_it_does_not_need() {
    let w = World::new("near");
    let long = |seed| noise(seed, LONG);
    let longer = |seed| noise(seed, LONG + 10);
    // A copy elsewhere of something here, and twice here.
    for f in ["here\\a", "there\\a2", "here\\b", "here\\b2"] {
        w.write(f, &long(if f.contains('a') { 1 } else { 2 }));
    }
    // As long as those, but no copy of anything here.
    w.write("there\\c", &long(3));
    w.write("there\\c2", &long(3));
    // No file here is this long.
    w.write("there\\d", &longer(4));
    w.write("there\\d2", &longer(4));
    let folder = |name: &str| Folder {
        path: w.at(name),
        disk: 0,
        names: fs::read_dir(w.0.join(name))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect(),
        project: false,
    };
    let all = [folder("here"), folder("there")];
    let look = |near: &str| {
        let check = Check::default();
        find(&all, 1, near, &check);
        let read = check.total.load(Relaxed);
        let found = check.found.into_inner().unwrap();
        let mut names: Vec<_> = found.iter().map(|t| w.names(t)).collect();
        names.sort();
        (read, names)
    };
    let (long, longer) = (LONG as u64, LONG as u64 + 10);
    let (read, names) = look(&w.at("here"));
    assert_eq!(read, 4 * long);
    assert_eq!(names, [["here\\a", "there\\a2"], ["here\\b", "here\\b2"]]);
    let (read, names) = look("");
    assert_eq!((read, names.len()), (6 * long + 2 * longer, 4));
}

#[test]
fn a_stopped_check_finds_nothing_more() {
    let w = World::new("stop");
    w.write("x\\a", &noise(1, LONG));
    w.write("x\\b", &noise(1, LONG));
    let check = Check::default();
    check.stop.store(true, Relaxed);
    let x = Folder {
        path: w.at("x"),
        disk: 0,
        names: vec!["a".into(), "b".into()],
        project: false,
    };
    find(&[x], 1, "", &check);
    assert!(check.found.into_inner().unwrap().is_empty());
    // And a clean-up that is stopped moves nothing more.
    let mut found = w.found(&["x"]).remove(0);
    let bin = Recycler::new().unwrap();
    found.clear(&[0], &bin, &|| true, |_, _| panic!("told to stop"));
    assert_eq!(found.here().len(), 2);
}

#[test]
fn what_belongs_to_an_app_is_not_looked_at() {
    let w = World::new("places");
    let big = vec![1; 1_200_000];
    for f in [
        "Videos\\a.mp4",
        "home\\Downloads\\setup.exe",
        // Something loose where anything can end up.
        "home\\Downloads\\loose.dll",
        "home\\loose.zip",
        "Backup\\2024\\b.mp4",
        // None of these.
        "Windows\\x.bin",
        "home\\AppData\\Roaming\\App\\x.bin",
        "Tools\\Editor\\editor.dll",
        "Tools\\Editor\\icudtl.dat",
        "Tools\\Editor\\resources\\app.asar",
        "Recorded\\x.pak",
        "D\\SteamLibrary\\steamapps\\common\\Game\\x.pak",
        "code\\web\\node_modules\\x.bin",
        "code\\py\\venv\\Lib\\site-packages\\x.bin",
        "code\\web\\.git\\objects\\pack\\x.pack",
        "$Recycle.Bin\\S-1\\$Rabc.mp4",
    ] {
        w.write(f, &big);
    }
    let only = w.0.to_str().unwrap();
    let root = format!("{}\\", &only[..2]);
    let tree = scan(only, &ScanOptions::default(), &Progress::default()).unwrap();
    let tree = tree.hang_below(&root, only);
    let places = Places {
        home: w.at("home"),
        windows: w.at("Windows"),
        ..Default::default()
    };
    let recorded = w.at("Recorded");
    let found = folders(&tree, &root, 7, &places, &[&recorded]);
    let mut all: Vec<String> = found
        .iter()
        .flat_map(|f| f.names.iter().map(|n| format!("{}\\{n}", f.path)))
        .collect();
    all.sort();
    let want = [
        "Backup\\2024\\b.mp4",
        "Videos\\a.mp4",
        "home\\Downloads\\setup.exe",
        "home\\loose.zip",
    ];
    assert_eq!(all, want.map(|f| w.at(f)));
    assert!(found.iter().all(|f| f.disk == 7));
}
