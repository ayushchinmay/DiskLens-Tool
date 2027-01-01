//! Builds a pretend PC and checks that every folder ends up with its own app.

use disklens_core::apps::{apps, Answers, App, How, Kind, Role};
use disklens_core::explain::tip;
use disklens_core::installed::{steam_library, Installed, Source};
use disklens_core::places::Places;
use disklens_core::{scan, Progress, ScanOptions, Tree};
use std::fs;
use std::path::{Path, PathBuf};

struct Pc {
    dir: PathBuf,
    places: Places,
    installed: Vec<Installed>,
}

impl Pc {
    fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("test-worlds")
            .join(format!("apps-{name}-{}", std::process::id()));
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
            windows: at("Windows"),
            documents: at("home\\Documents"),
            saved_games: at("home\\Saved Games"),
            programs: vec![at("Program Files")],
            ..Default::default()
        };
        Pc {
            dir,
            places,
            installed: Vec::new(),
        }
    }
    fn path(&self, rel: &str) -> String {
        self.dir.join(rel).to_str().unwrap().to_string()
    }
    /// A folder with one file of `kb` kilobytes. Disks hand out space in 4 KB
    /// steps, so only whole steps give the same size everywhere.
    fn folder(&self, rel: &str, kb: usize) {
        assert_eq!(kb % 4, 0);
        let d = self.dir.join(rel);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("x.bin"), vec![7u8; kb * 1024]).unwrap();
    }
    fn install(&mut self, name: &str, maker: &str, folder: &str) {
        let folders = if folder.is_empty() {
            vec![]
        } else if folder.contains(':') {
            vec![folder.to_string()]
        } else {
            vec![self.path(folder)]
        };
        self.installed.push(Installed {
            name: name.into(),
            maker: maker.into(),
            folders,
            ..Default::default()
        });
    }
    fn scan(&self) -> (String, Tree) {
        let only = self.dir.to_str().unwrap();
        let root = format!("{}\\", &only[..2]);
        let t = scan(only, &ScanOptions::default(), &Progress::default()).unwrap();
        (root.clone(), t.hang_below(&root, only))
    }
    fn apps(&self, answers: &Answers) -> Vec<App> {
        let (root, tree) = self.scan();
        let all = apps(&[(&root, &tree)], &self.places, &self.installed, answers);
        // Whatever the matching does, no byte may be counted twice.
        let sum: u64 = all.iter().map(|a| a.bytes).sum();
        assert!(sum <= tree.dirs[0].total_bytes);
        for a in &all {
            assert_eq!(a.bytes, a.spots.iter().map(|s| s.bytes).sum::<u64>());
        }
        all
    }
}
impl Drop for Pc {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn get<'a>(all: &'a [App], name: &str) -> &'a App {
    let names: Vec<_> = all.iter().map(|a| &a.name).collect();
    all.iter()
        .find(|a| a.name == name)
        .unwrap_or_else(|| panic!("no {name} in {names:?}"))
}
fn leaves(a: &App) -> Vec<&str> {
    let mut v: Vec<&str> = a
        .spots
        .iter()
        .map(|s| s.path.rsplit('\\').next().unwrap())
        .collect();
    v.sort();
    v
}
const KB: u64 = 1024;

#[test]
fn gathers_one_app_from_everywhere() {
    let mut pc = Pc::new("gather");
    pc.install(
        "Cool Paint 3.2.1 (x64)",
        "Cool Corp.",
        "Program Files\\CoolPaint\\bin",
    );
    pc.install("Other Tool", "Someone", "");
    pc.folder("Program Files\\CoolPaint\\bin", 400);
    pc.folder("home\\AppData\\Local\\cool-paint-updater", 40);
    pc.folder("home\\AppData\\Roaming\\Cool Paint", 80);
    pc.folder("home\\AppData\\Roaming\\com.cool.coolpaint", 20);
    pc.folder("home\\AppData\\Local\\Cool", 24);
    pc.folder("home\\Documents\\Cool Paint", 16);
    pc.folder("home\\AppData\\Roaming\\Otherwise", 12);
    let all = pc.apps(&Answers::new());
    let a = get(&all, "Cool Paint");
    assert_eq!(a.kind, Kind::App);
    assert_eq!(
        a.bytes,
        (400 + 40 + 80 + 20 + 24 + 16) * KB,
        "{:?}",
        a.spots
    );
    let role = |leaf: &str| {
        a.spots
            .iter()
            .find(|s| s.path.ends_with(leaf))
            .unwrap()
            .role
    };
    assert_eq!(role("Program Files\\CoolPaint"), Role::Program);
    assert_eq!(role("Roaming\\Cool Paint"), Role::Data);
    assert_eq!(role("Documents\\Cool Paint"), Role::Yours);
    assert_eq!(get(&all, "Otherwise").kind, Kind::Unknown);
}

#[test]
fn opens_folders_that_apps_share() {
    let mut pc = Pc::new("shared");
    pc.install(
        "Google Chrome",
        "Google LLC",
        "Program Files\\Google\\Chrome\\Application",
    );
    pc.install("Google Earth Pro", "Google", "");
    pc.folder("Program Files\\Google\\Chrome\\Application", 100);
    pc.folder("home\\AppData\\Local\\Google\\Chrome\\User Data", 200);
    pc.folder("home\\AppData\\Local\\Google\\GoogleEarth", 52);
    pc.folder("home\\AppData\\Local\\Google\\Mystery", 8);
    let all = pc.apps(&Answers::new());
    assert_eq!(get(&all, "Google Chrome").bytes, 300 * KB);
    assert_eq!(get(&all, "Google Earth").bytes, 52 * KB);
    assert_eq!(get(&all, "Other Google files").bytes, 8 * KB);
}

#[test]
fn the_users_own_folders_are_never_called_leftovers() {
    let pc = Pc::new("own");
    // Unity was removed, but the projects are the user's.
    pc.folder("home\\AppData\\Roaming\\UnityHub", 32);
    pc.folder("home\\Documents\\Unity", 92);
    pc.folder("home\\Documents\\Thesis", 92);
    pc.folder("home\\projects", 92);
    pc.folder("home\\.oldtool", 12);
    let all = pc.apps(&Answers::new());
    assert_eq!(get(&all, "Unity").bytes, 32 * KB);
    assert_eq!(get(&all, "Unity").kind, Kind::Unknown);
    assert_eq!(get(&all, "oldtool").kind, Kind::Unknown);
    for s in all.iter().flat_map(|a| &a.spots) {
        for own in ["\\home\\Documents", "\\home\\projects"] {
            assert!(!s.path.contains(own), "{}", s.path);
        }
    }
}

#[test]
fn games_are_counted_apart_from_their_store() {
    let mut pc = Pc::new("games");
    pc.install("Steam", "Valve Corporation", "Program Files\\Steam");
    pc.folder("Program Files\\Steam", 100);
    pc.folder("Program Files\\Steam\\steamapps\\common\\Sky Run", 500);
    pc.folder(
        "Program Files\\Steam\\steamapps\\workshop\\content\\77",
        252,
    );
    pc.folder("Program Files\\Steam\\steamapps\\common\\Old Game", 60);
    pc.folder("home\\Documents\\My Games\\Sky Run", 20);
    pc.folder("home\\AppData\\LocalLow\\Tiny Studio\\SkyRun", 12);
    let note = "\"AppState\"\n{\n\"appid\" \"77\"\n\"name\" \"Sky Run™ Deluxe\"\n\"installdir\" \"Sky Run\"\n}";
    let steam = pc.path("Program Files\\Steam");
    fs::write(format!("{steam}\\steamapps\\appmanifest_77.acf"), note).unwrap();
    let games = steam_library(&steam);
    assert_eq!((games.len(), games[0].source), (1, Source::Steam));
    pc.installed.extend(games);
    let all = pc.apps(&Answers::new());
    let g = get(&all, "Sky Run Deluxe");
    assert_eq!((g.kind, g.steam_id.as_str()), (Kind::Game, "77"));
    assert_eq!(g.bytes, (500 + 252 + 20 + 12) * KB, "{:?}", g.spots);
    assert_eq!(get(&all, "Old Game").kind, Kind::Unknown);
    let s = get(&all, "Steam").bytes;
    assert!((100 * KB..=112 * KB).contains(&s), "{s}");
}

#[test]
fn store_apps_match_by_exact_package_only() {
    let mut pc = Pc::new("store");
    pc.installed.push(Installed {
        name: "Nice Notes".into(),
        source: Source::Store,
        package: "123Maker.NiceNotes_abc".into(),
        ..Default::default()
    });
    pc.folder("home\\AppData\\Local\\Packages\\123Maker.NiceNotes_abc", 32);
    pc.folder("home\\AppData\\Local\\Packages\\999Gone.Removed_xyz", 20);
    pc.folder(
        "home\\AppData\\Local\\Packages\\Microsoft.Something_8wekyb3d8bbwe",
        12,
    );
    let all = pc.apps(&Answers::new());
    let n = get(&all, "Nice Notes");
    assert_eq!((n.bytes, n.spots[0].how), (32 * KB, How::Recorded));
    assert_eq!(get(&all, "Removed").kind, Kind::Unknown);
    assert_eq!(get(&all, "Windows").bytes, 12 * KB);
}

#[test]
fn bad_records_cannot_claim_too_much() {
    let mut pc = Pc::new("wide");
    let drive = format!("{}\\", &pc.path("")[..2]);
    let root_of = pc.path("Program Files");
    pc.install("Greedy One", "A", &root_of);
    pc.install("Greedy Two", "B", &drive);
    pc.install("Greedy Three", "C", "home");
    pc.install("Greedy Four", "D", "Windows");
    pc.install("Greedy Five", "E", "home\\AppData\\Local\\Programs");
    pc.install(
        "Photos",
        "Microsoft Corporation",
        "Program Files\\Microsoft OneDrive\\26.1",
    );
    pc.install("Microsoft OneDrive", "Microsoft Corporation", "");
    pc.folder("Program Files\\Real Thing", 100);
    pc.folder("Program Files\\Microsoft OneDrive\\26.1", 72);
    pc.folder("Windows\\System32", 52);
    let all = pc.apps(&Answers::new());
    assert!(!all.iter().any(|a| a.name.starts_with("Greedy")), "{all:?}");
    assert_eq!(get(&all, "Real Thing").kind, Kind::Unknown);
    assert_eq!(get(&all, "OneDrive").bytes, 72 * KB);
    assert_eq!(get(&all, "Windows").bytes, 52 * KB);
}

#[test]
fn a_makers_apps_share_one_row() {
    let mut pc = Pc::new("suite");
    pc.install("Acme Draw 5.1", "Acme, Inc.", "Program Files\\Acme\\Draw");
    pc.install("Acme Write 5.1", "Acme, Inc.", "Program Files\\Acme\\Write");
    pc.install("Lonely", "Solo Ltd", "");
    pc.folder("Program Files\\Acme\\Draw", 100);
    pc.folder("Program Files\\Acme\\Write", 60);
    pc.folder("home\\AppData\\Roaming\\Acme", 40);
    let all = pc.apps(&Answers::new());
    let a = get(&all, "Acme");
    assert_eq!(a.bytes, 200 * KB);
    assert_eq!(a.parts, ["Acme Draw", "Acme Write"]);
    assert_eq!(leaves(a), ["Acme", "Acme"]);
}

#[test]
fn the_user_has_the_last_word() {
    let mut pc = Pc::new("answers");
    pc.install("Cool Paint", "Cool", "Program Files\\Cool Paint");
    pc.folder("Program Files\\Cool Paint", 100);
    pc.folder("home\\AppData\\Local\\Odd Name", 40);
    pc.folder("home\\AppData\\Local\\Odd Name\\inner", 12);
    pc.folder("home\\AppData\\Roaming\\Cool Paint", 28);
    pc.folder("stuff\\brushes", 72);
    let mut answers = Answers::new();
    answers.insert(
        pc.path("home\\AppData\\Local\\Odd Name").to_lowercase(),
        "Cool Paint".into(),
    );
    answers.insert(
        pc.path("stuff\\brushes").to_lowercase(),
        "Cool Paint".into(),
    );
    answers.insert(
        pc.path("home\\AppData\\Roaming\\Cool Paint").to_lowercase(),
        String::new(),
    );
    answers.insert(pc.path("gone by now").to_lowercase(), "Cool Paint".into());
    let all = pc.apps(&answers);
    let a = get(&all, "Cool Paint");
    assert_eq!(a.bytes, (100 + 52 + 72) * KB, "{:?}", a.spots);
    assert_eq!(a.spots.iter().filter(|s| s.how == How::You).count(), 2);
    assert!(!all.iter().any(|a| a.name == "Odd Name"));
}

#[test]
fn tips_only_say_something_useful() {
    let pc = Pc::new("tips");
    let file = |rel: &str, name: &str| {
        pc.folder(rel, 4);
        fs::write(pc.dir.join(rel).join(name), vec![1u8; 3 << 20]).unwrap();
    };
    file("WSL\\DockerDesktop\\disk", "docker_data.vhdx");
    file("vm", "ext4.vhdx");
    file("WSL", "ext4.vhdx");
    file("steamapps\\workshop\\content\\77", "scene.pkg");
    file("home\\.platformio", "gcc.bin");
    file("home\\AppData\\Local\\Plain", "stuff.bin");
    let (root, tree) = pc.scan();
    let tip = |rel: &str| tip(&tree, &root, &pc.path(rel)).map_or(String::new(), |t| t.0 + &t.1);
    assert!(tip("WSL\\DockerDesktop").contains("used by Docker"));
    // Docker's disk inside it is listed under Docker.
    assert!(tip("vm").contains("virtual machine") && tip("WSL").contains("virtual machine"));
    assert!(tip("steamapps\\workshop\\content\\77").contains("Unsubscribe"));
    assert!(tip("home\\.platformio").contains("pio system prune"));
    assert_eq!(tip("home\\AppData\\Local\\Plain"), "");
    assert_eq!(tip("not there"), "");
}
