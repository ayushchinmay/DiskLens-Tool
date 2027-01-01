//! Builds a pretend user folder full of traps and checks what is offered.

use disklens_core::clean::{find, is_open, targets, Candidate, Group, Rule, Safety};
use disklens_core::explain::{explain, Kind};
use disklens_core::places::Places;
use disklens_core::recycle::{put_back, Kept, Recycler};
use disklens_core::{scan, Progress, ScanOptions, Tree};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const MB: usize = 1024 * 1024;

struct World {
    dir: PathBuf,
    places: Places,
}

impl World {
    fn new(name: &str) -> Self {
        // Not in `target`: that is itself a folder DiskLens offers to clear.
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("test-worlds")
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let at = |rel: &str| {
            let p = dir.join(rel);
            fs::create_dir_all(&p).unwrap();
            p.to_str().unwrap().to_string()
        };
        let places = Places {
            home: at("home"),
            local: at("home\\AppData\\Local"),
            roaming: at("home\\AppData\\Roaming"),
            program_data: at("ProgramData"),
            temp: at("home\\AppData\\Local\\Temp"),
            windows: at("Windows"),
            programs: vec![at("Program Files")],
            ..Default::default()
        };
        // Unreadable on purpose, so a real project around the tests is ignored.
        fs::write(dir.join(".git"), "not a repository").unwrap();
        World { dir, places }
    }
    fn file(&self, rel: &str, len: usize) -> PathBuf {
        let p = self.dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, vec![7u8; len]).unwrap();
        p
    }
    fn scan(&self) -> Tree {
        // Scans only this folder, then pretends the path starts at the drive.
        let root = format!("{}\\", &self.dir.to_str().unwrap()[..2]);
        let only = self.dir.to_str().unwrap();
        let t = scan(only, &ScanOptions::default(), &Progress::default()).unwrap();
        t.hang_below(&root, only)
    }
    fn offers(&self) -> Vec<(String, Candidate)> {
        let root = format!("{}\\", &self.dir.to_str().unwrap()[..2]);
        let strip = format!("{}\\", self.dir.to_str().unwrap());
        find(&self.scan(), &root, &self.places)
            .into_iter()
            .map(|c| (c.path.strip_prefix(&strip).unwrap().to_string(), c))
            .collect()
    }
    fn paths(&self) -> Vec<String> {
        let mut p: Vec<_> = self.offers().into_iter().map(|o| o.0).collect();
        p.sort();
        p
    }
    fn offer(&self, rel: &str) -> Option<Candidate> {
        self.offers().into_iter().find(|o| o.0 == rel).map(|o| o.1)
    }
}
impl Drop for World {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Sets every date on a file or folder, including the ones Explorer hides.
fn age(path: &Path, days: i64) {
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::*;
    let f = fs::OpenOptions::new()
        .access_mode(FILE_WRITE_ATTRIBUTES)
        .share_mode(7)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(path)
        .unwrap();
    let t = disklens_core::win::now() - days * 864_000_000_000;
    let info = FILE_BASIC_INFO {
        CreationTime: t,
        LastAccessTime: t,
        LastWriteTime: t,
        ChangeTime: t,
        FileAttributes: 0,
    };
    let size = std::mem::size_of::<FILE_BASIC_INFO>() as u32;
    let ok = unsafe {
        SetFileInformationByHandle(
            f.as_raw_handle() as _,
            FileBasicInfo,
            &info as *const _ as _,
            size,
        )
    };
    assert!(ok != 0);
}

fn git(dir: &Path, args: &[&str]) {
    let o = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        o.status.success(),
        "{args:?} {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

#[test]
fn offers_build_folders_only_in_real_projects() {
    let w = World::new("projects");
    // Real projects.
    w.file("code\\web\\package.json", 10);
    w.file("code\\web\\package-lock.json", 10);
    w.file("code\\web\\node_modules\\lib\\a.js", 30 * MB);
    w.file(
        "code\\web\\node_modules\\lib\\node_modules\\deep\\b.js",
        30 * MB,
    );
    w.file("code\\rust\\Cargo.toml", 10);
    w.file("code\\rust\\target\\CACHEDIR.TAG", 10);
    w.file("code\\rust\\target\\debug\\app.exe", 40 * MB);
    w.file("code\\py\\requirements.txt", 10);
    w.file("code\\py\\.venv\\pyvenv.cfg", 10);
    w.file("code\\py\\.venv\\Lib\\torch.dll", 30 * MB);
    w.file("games\\mine\\ProjectSettings\\x", 10);
    w.file("games\\mine\\Assets\\x", 10);
    w.file("games\\mine\\Library\\x", 25 * MB);
    // Traps: same names, but nothing proves they can be made again.
    w.file("code\\notes\\target\\thesis.docx", 30 * MB);
    w.file("code\\notes\\build\\photos.zip", 30 * MB);
    w.file("code\\loose\\node_modules\\x.js", 30 * MB);
    w.file("code\\shop-app\\package.json", 10);
    w.file("code\\shop-app\\node_modules\\x.js", 30 * MB);
    w.file("code\\cargo\\Cargo.toml", 10);
    w.file("code\\cargo\\target\\my-data.bin", 30 * MB);
    w.file("code\\py2\\.venv\\pyvenv.cfg", 30 * MB);
    w.file("books\\Library\\novel.pdf", 30 * MB);
    // Traps: installed apps, extensions and games.
    for app in [
        "home\\.vscode\\extensions\\tool",
        "home\\AppData\\Local\\Programs\\App\\thing",
        "Program Files\\App\\thing",
        "D\\SteamLibrary\\steamapps\\common\\Game",
        "tools\\App\\resources\\app",
    ] {
        w.file(&format!("{app}\\package.json"), 10);
        w.file(&format!("{app}\\package-lock.json"), 10);
        w.file(&format!("{app}\\node_modules\\x.js"), 30 * MB);
    }
    assert_eq!(
        w.paths(),
        [
            "code\\py\\.venv",
            "code\\rust\\target",
            "code\\web\\node_modules",
            "games\\mine\\Library"
        ]
    );
    let web = w.offer("code\\web\\node_modules").unwrap();
    assert_eq!(
        web.bytes,
        60 * MB as u64,
        "packages inside packages are not listed twice"
    );
    assert_eq!(
        (web.safety, web.idle_days),
        (Safety::Rebuild, Some(0)),
        "worked on today"
    );
}

#[test]
fn respects_what_git_keeps() {
    let w = World::new("git");
    let p = w.dir.join("code\\site");
    w.file("code\\site\\package.json", 10);
    w.file("code\\site\\node_modules\\x.js", 30 * MB);
    git(&p, &["init", "-q"]);
    git(&p, &["add", "package.json"]);
    assert!(
        w.offer("code\\site\\node_modules").is_some(),
        "Git project, folder not kept in Git"
    );
    git(&p, &["add", "-f", "node_modules"]);
    assert!(
        w.offer("code\\site\\node_modules").is_none(),
        "Git keeps this folder"
    );

    // A project cloned inside a build folder must survive.
    w.file("code\\r\\Cargo.toml", 10);
    w.file("code\\r\\target\\CACHEDIR.TAG", 10);
    w.file("code\\r\\target\\big", 30 * MB);
    assert!(w.offer("code\\r\\target").is_some());
    w.file("code\\r\\target\\sub\\.git\\config", 10);
    assert!(w.offer("code\\r\\target").is_none());
}

#[test]
fn project_folders_are_never_called_safe() {
    let w = World::new("idle");
    for (f, n) in [
        ("game\\Assets\\a", 10),
        ("game\\ProjectSettings\\p", 10),
        ("game\\Library\\x", 30 * MB),
        ("tool\\package.json", 10),
        ("tool\\yarn.lock", 10),
        ("tool\\node_modules\\x.js", 30 * MB),
        ("py\\requirements.txt", 10),
        ("py\\venv\\pyvenv.cfg", 30 * MB),
    ] {
        age(&w.file(f, n), 90);
    }
    let all = w.offers();
    assert_eq!(all.len(), 3);
    for (path, c) in &all {
        // However long ago: a tool may be started from these every day without
        // any file changing.
        assert!(c.idle_days.unwrap() >= 89, "{path}");
        assert_eq!((c.safety, c.group), (Safety::Rebuild, Group::Project));
    }
    fs::write(w.dir.join("game\\Assets\\a"), "edited").unwrap();
    assert_eq!(w.offer("game\\Library").unwrap().idle_days, Some(0));
}

#[test]
fn temporary_files_must_be_old_all_the_way_down() {
    let w = World::new("temp");
    let t = "home\\AppData\\Local\\Temp";
    age(&w.file(&format!("{t}\\old.tmp"), 6 * MB), 20);
    w.file(&format!("{t}\\new.tmp"), 6 * MB);
    age(&w.file(&format!("{t}\\olddir\\a\\x"), 6 * MB), 20);
    age(&w.file(&format!("{t}\\mixed\\a\\x"), 6 * MB), 20);
    w.file(&format!("{t}\\mixed\\a\\in-use-today"), 10);
    // Unpacked today, though the files inside carry an old date.
    age(&w.file(&format!("{t}\\fresh\\setup.exe"), 6 * MB), 400);
    for d in ["olddir\\a", "olddir", "mixed\\a", "mixed"] {
        age(&w.dir.join(t).join(d), 20);
    }
    let c = w.offer(t).unwrap();
    assert_eq!(c.rule, Rule::Temp);
    assert_eq!(c.bytes, 12 * MB as u64);
    let mut go: Vec<_> = targets(&c, &w.places, true).unwrap();
    go.sort();
    let name = |p: &String| p.rsplit('\\').next().unwrap().to_string();
    assert_eq!(
        go.iter().map(name).collect::<Vec<_>>(),
        ["old.tmp", "olddir"]
    );
}

/// Opens a file the way an app does that lets nobody else touch it.
fn hold(path: &Path) -> fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    let mut how = fs::OpenOptions::new();
    how.read(true).share_mode(0).open(path).unwrap()
}

fn names(paths: &[String]) -> Vec<&str> {
    let mut n: Vec<_> = paths
        .iter()
        .map(|p| p.rsplit('\\').next().unwrap())
        .collect();
    n.sort();
    n
}

#[test]
fn one_file_in_use_does_not_keep_a_whole_graphics_cache() {
    let w = World::new("graphics");
    let at = "home\\AppData\\Local\\NVIDIA\\DXCache";
    let f = |name: &str, mb: usize| w.file(&format!("{at}\\{name}"), mb * MB);
    f("free.nvph", 10);
    f("game\\a.val", 3);
    let busy = [f("busy.nvph", 20), f("pair.bin", 6), f("open\\b.val", 7)];
    f("pair.toc", 1);
    let held = busy.each_ref().map(|p| hold(p));

    // Only what can go is promised, and only that goes.
    let c = w.offer(at).unwrap();
    assert_eq!((c.bytes, c.files), (13 * MB as u64, 2));
    let go = targets(&c, &w.places, true).unwrap();
    assert_eq!(names(&go), ["free.nvph", "game"]);

    // Everything that could go is gone, so there is nothing left to offer.
    let bin = Recycler::new().unwrap();
    let moved: Vec<_> = go.iter().map(|p| bin.recycle(p).unwrap()).collect();
    assert_eq!(w.offer(at).map(|c| c.bytes), None);
    assert!(targets(&c, &w.places, true)
        .unwrap_err()
        .contains("is using it"));
    assert!(busy.iter().all(|p| p.exists()));

    // And back again, next to what the app went on using.
    for (from, to) in moved.iter().zip(&go) {
        put_back(from, to).unwrap();
    }
    drop(held);
    let c = w.offer(at).unwrap();
    assert_eq!((c.bytes, c.files), (47 * MB as u64, 6));
    assert_eq!(targets(&c, &w.places, true).unwrap().len(), 6);
}

#[test]
fn what_needs_an_administrator_is_shown_but_never_promised() {
    let w = World::new("locked");
    let t = "home\\AppData\\Local\\Temp";
    age(&w.file(&format!("{t}\\old.tmp"), 6 * MB), 20);
    let held = w.file(&format!("{t}\\held.tmp"), 6 * MB);
    age(&held, 20);
    age(&w.file(&format!("{t}\\update\\part\\x"), 8 * MB), 20);
    let dir = w.dir.join(t).join("update");
    let rights = |args: &[&str]| {
        let out = Command::new("icacls").arg(&dir).args(args).output();
        assert!(out.unwrap().status.success());
    };
    // Everyone may look and set dates, and nobody may delete.
    rights(&["/inheritance:r", "/grant:r", "*S-1-1-0:(OI)(CI)(RX,WA)"]);
    for d in ["update\\part\\x", "update\\part", "update"] {
        age(&w.dir.join(t).join(d), 20);
    }
    let held = hold(&held);
    let offers = w.offers();
    let plain: Vec<_> = offers.iter().filter(|o| !o.1.admin).collect();
    let locked: Vec<_> = offers.iter().filter(|o| o.1.admin).collect();
    let go = targets(&plain[0].1, &w.places, true);
    let refused = locked.first().map(|l| targets(&l.1, &w.places, true));
    drop(held);
    rights(&["/reset", "/T", "/Q"]);

    assert_eq!((plain.len(), plain[0].1.bytes), (1, 6 * MB as u64));
    assert_eq!(names(&go.unwrap()), ["old.tmp"]);
    assert_eq!(locked.len(), 1);
    assert_eq!(locked[0].1.title, "update");
    assert_eq!(locked[0].1.bytes, 8 * MB as u64);
    assert!(refused.unwrap().is_err());
}

#[test]
fn finds_known_caches_wherever_settings_put_them() {
    let mut w = World::new("known");
    for f in [
        "home\\AppData\\Local\\npm-cache\\_cacache\\x",
        // Tools that 'npx' runs from here.
        "home\\AppData\\Local\\npm-cache\\_npx\\1\\x",
        "home\\AppData\\Local\\Google\\Chrome\\User Data\\Default\\Cache\\x",
        "home\\AppData\\Local\\Google\\Chrome\\User Data\\Default\\Login Data",
        "home\\.cache\\torch\\hub\\x",
        "models\\torch\\hub\\checkpoints\\x",
        // Chosen by hand, and not always online any more.
        "home\\.cache\\huggingface\\hub\\x",
    ] {
        w.file(f, 10 * MB);
    }
    w.file("D\\SteamLibrary\\steamapps\\shadercache\\1\\x", 25 * MB);
    let at = |w: &World, r: &str| w.dir.join(r).to_str().unwrap().to_string();
    let set = |w: &mut World, k: &str, v: String| w.places.settings.insert(k.into(), v);
    let models = at(&w, "models\\torch");
    set(&mut w, "TORCH_HOME", models);
    // Dangerous settings: the cache "is" the whole user folder.
    let (all, home) = (at(&w, ""), at(&w, "home"));
    set(&mut w, "CARGO_HOME", all);
    set(&mut w, "PIP_CACHE_DIR", home);
    assert_eq!(
        w.paths(),
        [
            "D\\SteamLibrary\\steamapps\\shadercache",
            "home\\AppData\\Local\\Google\\Chrome\\User Data\\Default\\Cache",
            "home\\AppData\\Local\\npm-cache\\_cacache",
            "models\\torch\\hub",
        ]
    );
}

#[test]
fn a_setting_never_turns_a_users_folder_into_a_cache() {
    let mut w = World::new("settings");
    let at = |w: &World, r: &str| w.dir.join(r).to_str().unwrap().to_string();
    let set = |w: &mut World, k: &str, v: String| w.places.settings.insert(k.into(), v);
    for (pip, nuget) in [
        ("mine\\notes", "mine\\code"),
        ("mine\\\\notes", "mine\\code\\"),
    ] {
        w.file("mine\\notes\\http\\x", 10 * MB);
        w.file("mine\\notes\\thesis.docx", 10 * MB);
        w.file("mine\\code\\app\\1.0\\x", 10 * MB);
        for (k, v) in [("PIP_CACHE_DIR", pip), ("NUGET_PACKAGES", nuget)] {
            let v = at(&w, v);
            set(&mut w, k, v);
        }
        assert!(w.offers().is_empty(), "{:?}", w.paths());
    }

    // The same places, once there is nothing in them but the cache.
    fs::remove_file(w.dir.join("mine\\notes\\thesis.docx")).unwrap();
    w.file("mine\\code\\app\\1.0\\.nupkg.metadata", 10);
    assert_eq!(w.paths(), ["mine\\code", "mine\\notes"]);
    let c = w.offer("mine\\notes").unwrap();
    assert!(targets(&c, &w.places, true).is_ok());
    w.file("mine\\notes\\new.docx", 10);
    assert!(targets(&c, &w.places, true).is_err(), "looked at again");
}

#[test]
fn build_folders_with_something_of_the_users_are_left_alone() {
    let w = World::new("own-files");
    w.file("py\\setup.py", 10);
    w.file("py\\env\\pyvenv.cfg", 10);
    w.file("py\\env\\Lib\\x.pyd", 30 * MB);
    w.file("net\\app.csproj", 10);
    w.file("net\\obj\\meshes\\hero.obj", 30 * MB);
    assert_eq!(w.paths(), ["py\\env"]);
    w.file("py\\env\\my-script.py", 10);
    w.file("net\\obj\\project.assets.json", 10);
    assert_eq!(w.paths(), ["net\\obj"]);
}

/// A copy of a small Windows program that runs for a minute.
fn stand_in(at: &Path) -> std::process::Child {
    let windows = std::env::var("SystemRoot").unwrap();
    fs::create_dir_all(at.parent().unwrap()).unwrap();
    fs::copy(format!("{windows}\\System32\\PING.EXE"), at).unwrap();
    Command::new(at)
        .args(["-n", "60", "127.0.0.1"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
fn nothing_goes_from_under_a_running_program() {
    let w = World::new("running");
    w.file("py\\setup.py", 10);
    w.file("py\\venv\\pyvenv.cfg", 10);
    w.file("py\\venv\\Lib\\x.pyd", 30 * MB);
    let temp = "home\\AppData\\Local\\Temp";
    age(&w.file(&format!("{temp}\\tool\\data"), 6 * MB), 20);
    let mut python = stand_in(&w.dir.join("py\\venv\\Scripts\\python.exe"));
    let tool = w.dir.join(temp).join("tool");
    let mut other = stand_in(&tool.join("tool.exe"));
    for p in [tool.join("tool.exe"), tool] {
        age(&p, 20);
    }
    let venv = w.offer("py\\venv").unwrap();
    let said = targets(&venv, &w.places, true);
    let offered = w.offer(temp);
    for p in [&mut python, &mut other] {
        p.kill().unwrap();
        p.wait().unwrap();
    }
    assert!(said.unwrap_err().contains("program is running"));
    assert!(offered.is_none(), "{offered:?}");
    assert!(targets(&venv, &w.places, true).is_ok());
    assert!(w.offer(temp).is_some());
}

#[test]
fn a_project_cloned_after_the_scan_is_found() {
    let w = World::new("cloned");
    w.file("r\\Cargo.toml", 10);
    w.file("r\\target\\CACHEDIR.TAG", 10);
    w.file("r\\target\\big", 30 * MB);
    let c = w.offer("r\\target").unwrap();
    assert!(targets(&c, &w.places, true).is_ok());
    // A second working copy has a file of this name instead of a folder.
    w.file("r\\target\\deep\\copy\\.git", 10);
    let said = targets(&c, &w.places, true).unwrap_err();
    assert!(said.contains("Git project inside"), "{said}");
}

#[test]
fn a_git_list_in_two_files_is_not_guessed_at() {
    let w = World::new("split-git");
    let p = w.dir.join("site");
    w.file("site\\package.json", 10);
    w.file("site\\node_modules\\x.js", 30 * MB);
    git(&p, &["init", "-q"]);
    git(&p, &["add", "-f", "."]);
    git(&p, &["update-index", "--split-index"]);
    assert!(w.offer("site\\node_modules").is_none());
}

#[test]
fn promises_only_what_has_no_other_name_elsewhere() {
    let w = World::new("links");
    for p in ["a", "b"] {
        w.file(&format!("{p}\\package.json"), 10);
        w.file(&format!("{p}\\yarn.lock"), 10);
        w.file(&format!("{p}\\node_modules\\own.js"), 21 * MB);
    }
    let link = |from: &str, to: &str| {
        let to = w.dir.join(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        fs::hard_link(w.dir.join(from), to).unwrap();
    };
    // In a store that stays, in both projects, and twice in the same one.
    w.file("store\\s.js", 9 * MB);
    link("store\\s.js", "a\\node_modules\\s.js");
    w.file("a\\node_modules\\both.js", 8 * MB);
    link("a\\node_modules\\both.js", "b\\node_modules\\both.js");
    w.file("b\\node_modules\\twice.js", 7 * MB);
    link("b\\node_modules\\twice.js", "b\\node_modules\\in\\twice.js");
    let size = |p: &str| w.offer(&format!("{p}\\node_modules")).unwrap().bytes / MB as u64;
    assert_eq!((size("a"), size("b")), (21, 28));
}

#[test]
fn crash_reports_of_windows_are_shown_for_an_administrator() {
    let w = World::new("reports");
    age(&w.file("Windows\\LiveKernelReports\\old.dmp", 30 * MB), 20);
    w.file("Windows\\LiveKernelReports\\new.dmp", 30 * MB);
    age(&w.file("Windows\\MEMORY.DMP", 20 * MB), 20);
    age(&w.file("Windows\\System32\\big.dll", 90 * MB), 20);
    let all: Vec<_> = w
        .offers()
        .into_iter()
        .map(|(path, c)| (path, c.bytes / MB as u64, c.admin))
        .collect();
    assert_eq!(
        all,
        [
            ("Windows\\LiveKernelReports".to_string(), 30, true),
            ("Windows\\MEMORY.DMP".to_string(), 20, true)
        ]
    );
}

#[test]
fn nothing_installed_is_ever_offered() {
    let w = World::new("installed");
    for f in [
        "home\\AppData\\Roaming\\Python\\Python312\\site-packages\\matplotlib\\x.pyd",
        "home\\AppData\\Local\\Programs\\Python\\Lib\\site-packages\\numpy\\x.pyd",
        "home\\AppData\\Roaming\\npm\\node_modules\\typescript\\x.js",
        "home\\miniconda3\\pkgs\\x",
        "home\\.vscode\\extensions\\python\\x",
        "home\\AppData\\Local\\uv\\cache\\archive-v0\\1\\x",
        "home\\AppData\\Local\\ms-playwright\\mcp-chrome-profile\\x",
        "home\\AppData\\Local\\pip\\cache\\http-v2\\x",
    ] {
        w.file(f, 30 * MB);
    }
    let all = w.offers();
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].0, "home\\AppData\\Local\\pip\\cache");
    assert_eq!(all[0].1.safety, Safety::Safe);
}

#[test]
fn nothing_that_signs_people_out_is_ever_offered() {
    let w = World::new("signed-in");
    let local = "home\\AppData\\Local";
    let steam = format!("{local}\\Steam\\htmlcache");
    for f in ["Cache", "Code Cache", "Network", "Local Storage"] {
        w.file(&format!("{steam}\\{f}\\x"), 10 * MB);
        w.file(&format!("{steam}\\Default\\{f}\\x"), 10 * MB);
    }
    w.file(&format!("{steam}\\Network\\Cookies"), 10);
    assert_eq!(
        w.paths(),
        [
            "Cache",
            "Code Cache",
            "Default\\Cache",
            "Default\\Code Cache"
        ]
        .map(|f| format!("{steam}\\{f}"))
    );

    // Should an app ever start keeping sign-ins in what was a plain cache.
    let discord = "home\\AppData\\Roaming\\discord\\Cache";
    w.file(&format!("{discord}\\x"), 10 * MB);
    let c = w.offer(discord).unwrap();
    if !is_open("Discord") {
        assert_eq!(
            targets(&c, &w.places, true).unwrap(),
            std::slice::from_ref(&c.path)
        );
    }
    let cookies = w.file(&format!("{discord}\\a\\Cookies"), 10);
    assert!(targets(&c, &w.places, true).is_err());
    fs::remove_file(cookies).unwrap();
    w.file(&format!("{discord}\\a\\Local Storage\\x"), 10);
    assert!(targets(&c, &w.places, true).is_err());
    assert!(w.offer(discord).is_none());
}

#[test]
fn leaves_an_app_alone_while_it_is_open() {
    let w = World::new("open");
    if is_open("Cursor") {
        return;
    }
    w.file("home\\AppData\\Roaming\\Cursor\\CachedData\\x", 10 * MB);
    let c = w
        .offer("home\\AppData\\Roaming\\Cursor\\CachedData")
        .unwrap();
    assert!(targets(&c, &w.places, true).is_ok());
    let mut app = stand_in(&w.dir.join("Cursor.exe"));
    let said = targets(&c, &w.places, true);
    app.kill().unwrap();
    app.wait().unwrap();
    assert!(said.unwrap_err().contains("Cursor is open"));
    assert!(targets(&c, &w.places, true).is_ok());
}

#[test]
fn checks_again_right_before_removing() {
    let w = World::new("recheck");
    let make = |n: &str| {
        w.file(&format!("{n}\\package.json"), 10);
        w.file(&format!("{n}\\yarn.lock"), 10);
        w.file(&format!("{n}\\node_modules\\x.js"), 30 * MB);
    };
    for n in ["ok", "unmarked", "replaced", "linked", "gone"] {
        make(n);
    }
    let c = |n: &str| w.offer(&format!("{n}\\node_modules")).unwrap();
    let all = ["ok", "unmarked", "replaced", "linked", "gone"].map(c);
    fs::remove_file(w.dir.join("unmarked\\package.json")).unwrap();
    fs::remove_dir_all(w.dir.join("replaced\\node_modules")).unwrap();
    w.file("replaced\\node_modules\\my-only-copy.doc", 10);
    let precious = w.file("precious\\thesis.doc", 10);
    fs::remove_dir_all(w.dir.join("linked\\node_modules")).unwrap();
    let link = w.dir.join("linked\\node_modules");
    let made = Command::new("cmd")
        .args([
            "/c",
            "mklink",
            "/J",
            link.to_str().unwrap(),
            precious.parent().unwrap().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(made.status.success());
    fs::remove_dir_all(w.dir.join("gone\\node_modules")).unwrap();
    let got = all.each_ref().map(|c| targets(c, &w.places, true));
    assert_eq!(got[0].as_ref().unwrap(), &vec![all[0].path.clone()]);
    for (i, want) in [
        (1, "no longer looks safe"),
        (2, "replaced"),
        (3, "another place"),
        (4, "already gone"),
    ] {
        let e = got[i].as_ref().unwrap_err();
        assert!(e.contains(want), "{i}: {e}");
    }
    fs::remove_dir(&link).unwrap();
}

/// Deletes one of our own test items from the Recycle Bin.
fn tidy_bin(at: &str) {
    assert!(
        at.contains("$Recycle.Bin") || at.contains("$RECYCLE.BIN"),
        "{at}"
    );
    let note = at
        .replacen("\\$R", "\\$I", 2)
        .replace("$Iecycle.Bin", "$Recycle.Bin")
        .replace("$IECYCLE.BIN", "$RECYCLE.BIN");
    let p = Path::new(at);
    if p.is_dir() {
        fs::remove_dir_all(p).unwrap()
    } else {
        fs::remove_file(p).unwrap()
    }
    fs::remove_file(note).unwrap();
}

#[test]
fn recycling_is_all_or_nothing() {
    let w = World::new("recycle");
    let bin = Recycler::new().unwrap();
    let s = |p: PathBuf| p.to_str().unwrap().to_string();

    // A folder with a junction in it: what the junction points at survives.
    w.file("a\\sub\\f.txt", 1000);
    let keep = w.file("keep\\thesis.doc", 1000);
    let link = w.dir.join("a\\link");
    let ok = Command::new("cmd")
        .args([
            "/c",
            "mklink",
            "/J",
            link.to_str().unwrap(),
            keep.parent().unwrap().to_str().unwrap(),
        ])
        .output()
        .unwrap();
    assert!(ok.status.success());
    let at = bin.recycle(&s(w.dir.join("a"))).unwrap();
    assert!(!w.dir.join("a").exists());
    assert_eq!(
        fs::read(Path::new(&at).join("sub\\f.txt")).unwrap().len(),
        1000,
        "recoverable"
    );
    fs::remove_dir(Path::new(&at).join("link")).unwrap();
    tidy_bin(&at);
    assert!(keep.exists());

    // Something inside is open: nothing at all should move.
    use std::os::windows::fs::OpenOptionsExt;
    w.file("busy\\one.txt", 10);
    let open = w.file("busy\\two.txt", 10);
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&open)
        .unwrap();
    assert_eq!(
        bin.recycle(&s(w.dir.join("busy"))).unwrap_err(),
        Kept::InUse
    );
    drop(held);
    assert!(w.dir.join("busy\\one.txt").exists() && open.exists());

    assert_eq!(
        bin.recycle(&s(w.dir.join("never-was"))).unwrap_err(),
        Kept::Gone
    );
}

#[test]
fn a_name_windows_misreads_never_takes_something_else_along() {
    let w = World::new("odd-names");
    let bin = Recycler::new().unwrap();
    let keep = w.file("notes", 10);
    let odd = format!("\\\\?\\{}\\notes.", w.dir.display());
    fs::write(&odd, "x").unwrap();
    let said = bin.recycle(&odd[4..]).unwrap_err();
    assert_eq!(said, Kept::OddName);
    assert!(keep.exists() && Path::new(&odd).exists());
    fs::remove_file(&odd).unwrap();
}

#[test]
fn what_was_moved_can_be_put_back() {
    let w = World::new("undo");
    let bin = Recycler::new().unwrap();
    let s = |p: &Path| p.to_str().unwrap().to_string();
    let (f, loose) = (w.file("cache\\sub\\f.txt", 1000), w.file("loose.tmp", 50));
    let cache = w.dir.join("cache");
    let (a, b) = (
        bin.recycle(&s(&cache)).unwrap(),
        bin.recycle(&s(&loose)).unwrap(),
    );
    assert!(!cache.exists() && !loose.exists());
    for (at, place) in [(&a, &cache), (&b, &loose)] {
        put_back(at, &s(place)).unwrap();
        assert!(!Path::new(at).exists());
        let note = at.replacen("\\$R", "\\$I", 2);
        let note = note.replace("$Iecycle.Bin", "$Recycle.Bin");
        let note = note.replace("$IECYCLE.BIN", "$RECYCLE.BIN");
        assert!(!Path::new(&note).exists(), "the bin still lists it");
        assert!(put_back(at, &s(place)).is_err(), "only once");
    }
    assert_eq!(fs::read(&f).unwrap().len(), 1000);
    assert_eq!(fs::read(&loose).unwrap().len(), 50);

    // The app made a new one in the meantime. Both stay.
    for (place, new) in [(&cache, "cache\\new.txt"), (&loose, "loose.tmp")] {
        let at = bin.recycle(&s(place)).unwrap();
        let new = w.file(new, 7);
        let e = put_back(&at, &s(place)).unwrap_err();
        assert!(e.contains("already made a new one"), "{e}");
        assert_eq!(fs::read(&new).unwrap().len(), 7);
        tidy_bin(&at);
    }
    // Never a way to move anything else around.
    assert!(put_back(&s(&loose), &s(&w.dir.join("x"))).is_err());
    assert!(loose.exists());
}

#[test]
fn refuses_when_windows_would_delete_for_good() {
    // A path this long can't go in the bin, so Windows would just delete it.
    let w = World::new("toolong");
    let mut deep = PathBuf::from(format!("\\\\?\\{}", w.dir.display()));
    for i in 0..12 {
        deep.push(format!("{i:02}-a-folder-with-quite-a-long-name"));
    }
    fs::create_dir_all(&deep).unwrap();
    let f = deep.join("only-copy.txt");
    fs::write(&f, "precious").unwrap();
    let r = Recycler::new()
        .unwrap()
        .recycle(f.to_str().unwrap().trim_start_matches("\\\\?\\"));
    match r {
        Err(_) => assert_eq!(fs::read(&f).unwrap(), b"precious"),
        Ok(at) => {
            assert!(Path::new(&at).exists(), "moved, so it must be recoverable");
            tidy_bin(&at);
        }
    }
    fs::remove_dir_all(format!("\\\\?\\{}", w.dir.display())).unwrap();
}

#[test]
fn explains_the_big_things() {
    let w = World::new("explain");
    let big = |rel: &str| {
        let f = w.file(rel, 10);
        let f = fs::OpenOptions::new().write(true).open(f).unwrap();
        f.set_len(1_200 * MB as u64).unwrap();
    };
    big("home\\Downloads\\linux.iso");
    big("ai\\checkpoints\\big.safetensors");
    big("SteamLibrary\\steamapps\\common\\Some Game\\data.pak");
    big("WSL\\DockerDesktop\\disk.vhdx");
    big("Program Files\\Big App\\app.dll");
    let root = format!("{}\\", &w.dir.to_str().unwrap()[..2]);
    let all = explain(&w.scan(), &root, &w.places);
    let got: Vec<_> = all
        .iter()
        .map(|t| (t.name.as_str(), t.kind, t.what.as_str()))
        .collect();
    // Everything sits below the test folder, which is itself not a shelf, so
    // look inside it the way the app looks inside a drive.
    assert_eq!(got.len(), 1, "{got:?}");
    let t = w.scan();
    let inner =
        disklens_core::explain::explain_below(&t, &root, &w.places, w.dir.to_str().unwrap());
    let find = |n: &str| {
        inner
            .iter()
            .find(|t| t.name == n)
            .unwrap_or_else(|| panic!("{n} missing"))
    };
    assert_eq!(find("Some Game").kind, Kind::Game);
    assert!(find("Some Game").advice.contains("Steam"));
    assert_eq!(find("WSL").kind, Kind::VirtualDisk);
    assert!(find("WSL").what.contains("Docker") && find("WSL").advice.contains("loses everything"));
    assert!(find("ai").what.contains("AI model files"));
    assert!(find("Downloads").what.contains("installers"));
    assert_eq!(find("Big App").kind, Kind::Program);
}

#[test]
fn removing_a_folder_updates_the_totals() {
    let w = World::new("forget");
    w.file("a\\b\\x.bin", 3 * MB);
    w.file("a\\y.bin", 2 * MB);
    let mut t = scan(
        w.dir.to_str().unwrap(),
        &ScanOptions::default(),
        &Progress::default(),
    )
    .unwrap();
    let before = t.dirs[0].total_bytes;
    let b = t.find(&["a", "b"]).unwrap();
    t.forget(&[b]);
    assert_eq!(t.dirs[0].total_bytes, before - 3 * MB as u64);
    assert_eq!(
        t.dirs[t.find(&["a"]).unwrap() as usize].total_bytes,
        2 * MB as u64
    );
    assert_eq!(t.files.len(), 1);
}

#[test]
fn removing_loose_files_and_filling_the_bin_keep_the_totals_right() {
    let w = World::new("forget-files");
    w.file("temp\\big.bin", 3 * MB);
    w.file("temp\\small.txt", 40_000);
    w.file("temp\\stays.bin", 2 * MB);
    w.file("temp\\old\\x.bin", 4 * MB);
    w.file("bin\\keep.txt", 40_000);
    let mut t = scan(
        w.dir.to_str().unwrap(),
        &ScanOptions::default(),
        &Progress::default(),
    )
    .unwrap();
    let (before, files) = (t.dirs[0].total_bytes, t.dirs[0].total_files);
    let temp = t.find(&["temp"]).unwrap();
    let inside = disklens_core::clean::Inside::of(&t, temp);
    let size = |n: &str| inside.size(&format!("{}\\temp\\{n}", w.dir.display())).0;
    let gone = vec![
        ("big.bin".to_string(), size("big.bin")),
        ("small.txt".to_string(), size("small.txt")),
    ];
    let moved = gone[0].1 + gone[1].1;
    assert!(moved >= 3 * MB as u64 + 40_000, "{gone:?}");
    t.forget_files(temp, &gone);
    assert_eq!(t.dirs[0].total_bytes, before - moved);
    assert_eq!(t.dirs[0].total_files, files - 2);
    assert_eq!(t.child_files(temp).len(), 1, "only the big file that stays");

    // Moving to the bin frees nothing until it is emptied.
    let bin = t.find(&["bin"]).unwrap();
    let _ = t.credit(bin, moved);
    assert_eq!(t.dirs[0].total_bytes, before);
    let in_bin = t.dirs[bin as usize].total_bytes;
    t.forget(&[bin]);
    assert_eq!(t.dirs[0].total_bytes, before - in_bin);
    assert_eq!(t.dirs[bin as usize].total_bytes, 0);
}
