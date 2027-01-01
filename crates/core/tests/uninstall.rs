//! Takes apps off a pretend PC and checks what is called left behind.

mod pc;

use disklens_core::apps::Answers;
use disklens_core::installed::{Installed, Source};
use disklens_core::uninstall::{left_behind, ready, Left, Sort};
use pc::Pc;
use std::fs;
use std::process::Command;

impl Pc {
    /// Forgets an installed app, and says what it left.
    fn uninstall(&mut self, name: &str) -> (Installed, Vec<Left>) {
        let at = self.installed.iter().position(|i| i.name == name).unwrap();
        let gone = self.installed.remove(at);
        let left = self.left(&gone, &Answers::new());
        (gone, left)
    }
    fn left(&self, gone: &Installed, answers: &Answers) -> Vec<Left> {
        let (root, tree) = self.scan();
        left_behind(
            &[(&root, &tree)],
            &self.places,
            answers,
            gone,
            &self.installed,
        )
    }
    /// What is left, each with its path below the pretend PC.
    fn short(&self, left: &[Left]) -> Vec<(Sort, String)> {
        let base = self.dir.to_str().unwrap().len() + 1;
        let mut all: Vec<_> = left
            .iter()
            .map(|l| (l.sort, l.path[base..].into()))
            .collect();
        all.sort();
        all
    }
    fn ready(&self, l: &Left, gone: &Installed) -> Result<(), String> {
        ready(l, gone, &self.installed, &self.places)
    }
}

fn want(list: &[(Sort, &str)]) -> Vec<(Sort, String)> {
    let mut all: Vec<_> = list
        .iter()
        .map(|(s, p)| (*s, p.replace('/', "\\")))
        .collect();
    all.sort();
    all
}

#[test]
fn finds_everything_one_app_left() {
    let mut pc = Pc::new("left-all");
    pc.install(
        "Cool Notes 2.1 (x64)",
        "Cool Ltd",
        "Program Files\\Cool Notes",
    );
    pc.install("Other", "Someone", "Program Files\\Other");
    for (folder, kb) in [
        ("Program Files\\Cool Notes\\plugins", 8),
        ("home\\AppData\\Local\\CoolNotes", 20),
        ("home\\AppData\\Local\\cool notes-updater", 4),
        ("home\\AppData\\Roaming\\Cool Notes", 12),
        ("home\\AppData\\Local\\Temp\\CoolNotes", 4),
        ("home\\AppData\\Local\\Temp\\other", 4),
        ("home\\Documents\\Cool Notes", 40),
        ("Program Files\\Other", 8),
        ("home\\AppData\\Local\\Other", 8),
        ("home\\AppData\\Local\\Coolness", 8),
        ("home\\AppData\\Local\\CrashDumps", 4),
    ] {
        pc.folder(folder, kb);
    }
    let dumps = pc.path("home\\AppData\\Local\\CrashDumps");
    fs::write(format!("{dumps}\\CoolNotes.exe.12.dmp"), "x").unwrap();
    fs::write(format!("{dumps}\\other.exe.12.dmp"), "x").unwrap();

    let (gone, left) = pc.uninstall("Cool Notes 2.1 (x64)");
    let all = [
        (Sort::Program, "Program Files/Cool Notes"),
        (Sort::Program, "home/AppData/Local/Temp/CoolNotes"),
        (
            Sort::Program,
            "home/AppData/Local/CrashDumps/CoolNotes.exe.12.dmp",
        ),
        (Sort::Data, "home/AppData/Local/CoolNotes"),
        (Sort::Data, "home/AppData/Local/cool notes-updater"),
        (Sort::Data, "home/AppData/Roaming/Cool Notes"),
        (Sort::Yours, "home/Documents/Cool Notes"),
    ];
    assert_eq!(pc.short(&left), want(&all));
    let program = left
        .iter()
        .find(|l| l.path.ends_with("s\\Cool Notes"))
        .unwrap();
    assert_eq!((program.bytes, program.files), (8 * 1024, 1));

    for l in &left {
        assert_eq!(pc.ready(l, &gone).is_ok(), l.sort != Sort::Yours, "{l:?}");
    }
    // While it is still installed, nothing of it is left over.
    pc.installed.push(gone.clone());
    let none = pc.left(&gone, &Answers::new());
    assert!(none
        .iter()
        .all(|l| l.sort == Sort::Unsure || l.sort == Sort::Program));
    for l in &none {
        let recorded = l.path.contains("Program Files");
        assert!(!recorded || pc.ready(l, &gone).is_err(), "{l:?}");
    }
}

#[test]
fn others_of_the_same_maker_keep_what_they_share() {
    let mut pc = Pc::new("left-maker");
    pc.install(
        "Adobe Photoshop 2026",
        "Adobe Inc.",
        "Program Files\\Adobe\\Adobe Photoshop 2026",
    );
    pc.install(
        "Adobe Lightroom",
        "Adobe Inc.",
        "Program Files\\Adobe\\Adobe Lightroom",
    );
    pc.folder("Program Files\\Adobe\\Adobe Photoshop 2026", 8);
    pc.folder("Program Files\\Adobe\\Adobe Lightroom", 8);
    pc.folder("home\\AppData\\Roaming\\Adobe\\Common", 20);
    let (_, left) = pc.uninstall("Adobe Photoshop 2026");
    let own = [(Sort::Program, "Program Files/Adobe/Adobe Photoshop 2026")];
    assert_eq!(pc.short(&left), want(&own));
    // The last one leaves the rest.
    fs::remove_dir_all(pc.path("Program Files\\Adobe\\Adobe Photoshop 2026")).unwrap();
    let (_, left) = pc.uninstall("Adobe Lightroom");
    let rest = [
        (Sort::Program, "Program Files/Adobe"),
        (Sort::Data, "home/AppData/Roaming/Adobe"),
    ];
    assert_eq!(pc.short(&left), want(&rest));
}

#[test]
fn whatever_others_may_need_is_only_for_looking_at() {
    let mut pc = Pc::new("left-unsure");
    pc.install("Paint Box", "Bright Studios", "Program Files\\Paint Box");
    pc.install("Guest", "Else", "home\\AppData\\Local\\Paint Box\\guest");
    for n in ["guest", "a1", "b2", "c3"] {
        pc.folder(&format!("home\\AppData\\Local\\Paint Box\\{n}"), 8);
    }
    pc.folder("home\\AppData\\Local\\BrightStudios", 8);
    pc.folder("home\\AppData\\Roaming\\PaintBoxPlus", 8);
    pc.folder("home\\Paint Box", 8);
    let (gone, left) = pc.uninstall("Paint Box");
    let all = [
        // Another app lives in there.
        (Sort::Unsure, "home/AppData/Local/Paint Box"),
        // Only much like it, or outside the usual places.
        (Sort::Unsure, "home/AppData/Roaming/PaintBoxPlus"),
        (Sort::Unsure, "home/Paint Box"),
    ];
    let mut got = pc.short(&left);
    got.retain(|l| !l.1.ends_with("BrightStudios"));
    assert_eq!(got, want(&all));
    assert!(left
        .iter()
        .all(|l| !l.why.is_empty() && pc.ready(l, &gone).is_err()));
}

#[test]
fn a_folder_the_user_chose_may_hold_their_own_things() {
    let mut pc = Pc::new("left-chosen");
    pc.install("Cool Torrents", "", "home\\Torrents");
    pc.install("Cool Notes", "", "home\\Cool Notes");
    pc.folder("home\\Torrents", 8);
    pc.folder("home\\Cool Notes", 8);
    pc.folder("home\\OneDrive", 8);
    let (_, left) = pc.uninstall("Cool Torrents");
    assert_eq!(pc.short(&left), want(&[(Sort::Unsure, "home/Torrents")]));
    let (_, left) = pc.uninstall("Cool Notes");
    assert_eq!(pc.short(&left), want(&[(Sort::Program, "home/Cool Notes")]));
    pc.install("Microsoft OneDrive", "Microsoft Corporation", "");
    let (gone, left) = pc.uninstall("Microsoft OneDrive");
    assert_eq!(pc.short(&left), want(&[(Sort::Yours, "home/OneDrive")]));
    assert!(pc.ready(&left[0], &gone).is_err());
}

#[test]
fn a_folder_named_after_the_maker_is_not_taken_for_granted() {
    let mut pc = Pc::new("left-lent");
    pc.install("Paint Box", "Bright Pixels", "");
    pc.folder("home\\AppData\\Local\\BrightPixels", 8);
    let (_, left) = pc.uninstall("Paint Box");
    let maker = [(Sort::Unsure, "home/AppData/Local/BrightPixels")];
    assert_eq!(pc.short(&left), want(&maker));
}

#[test]
fn what_is_certain_shows_through_the_folder_around_it() {
    let mut pc = Pc::new("left-around");
    pc.install(
        "Cool Notes",
        "Striped Works",
        "Program Files\\Striped Works\\Cool Notes",
    );
    pc.folder("Program Files\\Striped Works\\Cool Notes", 8);
    pc.folder("Program Files\\Striped Works\\More", 8);
    // The only one on a shelf that is on another shelf.
    pc.install(
        "Cool Paint",
        "",
        "home\\AppData\\Local\\Programs\\Cool Paint",
    );
    pc.folder("home\\AppData\\Local\\Programs\\Cool Paint", 8);
    let (_, left) = pc.uninstall("Cool Notes");
    let notes = (Sort::Program, "Program Files/Striped Works/Cool Notes");
    assert_eq!(pc.short(&left), want(&[notes]));
    let (_, left) = pc.uninstall("Cool Paint");
    let paint = (Sort::Program, "home/AppData/Local/Programs/Cool Paint");
    assert_eq!(pc.short(&left), want(&[paint]));
}

#[test]
fn a_bad_record_never_offers_a_whole_shelf() {
    let mut pc = Pc::new("left-wide");
    for (n, folder) in [
        "Program Files",
        "home",
        "home\\AppData\\Local",
        "Windows\\Oops",
        "C:\\",
    ]
    .iter()
    .enumerate()
    {
        pc.install(&format!("Oops {n}"), "", folder);
    }
    pc.folder("Windows\\Oops", 8);
    pc.folder("home\\AppData\\Local\\Keep", 8);
    for n in 0..5 {
        let (_, left) = pc.uninstall(&format!("Oops {n}"));
        assert!(left.is_empty(), "{left:?}");
    }
}

#[test]
fn the_users_own_answer_counts() {
    let mut pc = Pc::new("left-said");
    pc.install("Cool Notes", "", "");
    pc.folder("home\\AppData\\Local\\zx81", 8);
    let gone = pc.installed.remove(0);
    let path = pc.path("home\\AppData\\Local\\zx81").to_lowercase();
    let answers = Answers::from([(path, "Cool Notes".to_string())]);
    let said = [(Sort::Data, "home/AppData/Local/zx81")];
    assert_eq!(pc.short(&pc.left(&gone, &answers)), want(&said));
    assert!(pc.left(&gone, &Answers::new()).is_empty());
}

#[test]
fn games_inside_steams_folder_can_go() {
    let mut pc = Pc::new("left-steam");
    pc.install("Steam", "Valve Corporation", "Program Files\\Steam");
    pc.folder("Program Files\\Steam\\steamapps\\common\\Night Circuit", 8);
    pc.folder("Program Files\\Steam\\bin", 8);
    let gone = Installed {
        name: "Night Circuit".into(),
        source: Source::Steam,
        folders: vec![pc.path("Program Files\\Steam\\steamapps\\common\\Night Circuit")],
        steam_id: "42".into(),
        ..Default::default()
    };
    let left = pc.left(&gone, &Answers::new());
    let game = [(
        Sort::Program,
        "Program Files/Steam/steamapps/common/Night Circuit",
    )];
    assert_eq!(pc.short(&left), want(&game));
    assert_eq!(pc.ready(&left[0], &gone), Ok(()));
}

#[test]
fn looks_once_more_before_anything_moves() {
    let mut pc = Pc::new("left-ready");
    pc.install("Cool Notes", "", "");
    for n in ["CoolNotes", "Cool Notes", "cool-notes"] {
        pc.folder(&format!("home\\AppData\\Local\\{n}"), 8);
    }
    let (gone, left) = pc.uninstall("Cool Notes");
    let at = |end: &str| left.iter().find(|l| l.path.ends_with(end)).unwrap();
    assert_eq!(left.len(), 3);

    let (new, git, link) = (at("\\CoolNotes"), at("Cool Notes"), at("cool-notes"));
    assert_eq!(pc.ready(new, &gone), Ok(()));
    fs::rename(&new.path, format!("{}-old", new.path)).unwrap();
    assert!(pc.ready(new, &gone).unwrap_err().contains("already gone"));
    fs::create_dir(&new.path).unwrap();
    assert!(pc.ready(new, &gone).unwrap_err().contains("replaced"));

    fs::create_dir_all(format!("{}\\deep\\.git", git.path)).unwrap();
    assert!(pc.ready(git, &gone).unwrap_err().contains("Git project"));

    fs::rename(&link.path, format!("{}-old", link.path)).unwrap();
    let to = pc.path("home\\Documents");
    let made = Command::new("cmd")
        .args(["/c", "mklink", "/J", &link.path, &to])
        .output();
    assert!(made.unwrap().status.success());
    assert!(pc.ready(link, &gone).unwrap_err().contains("another place"));
    fs::remove_dir(&link.path).unwrap();
}

#[test]
fn finds_dead_shortcuts_only() {
    let mut pc = Pc::new("left-links");
    pc.install("Cool Notes", "", "Program Files\\Cool Notes");
    pc.folder("Program Files\\Cool Notes", 4);
    let (menu, desk) = (
        pc.path("home\\Start Menu\\Programs\\Cool"),
        pc.path("home\\Desktop"),
    );
    fs::create_dir_all(&menu).unwrap();
    let exe = pc.path("Program Files\\Cool Notes\\cool.exe");
    let there = pc.path("Program Files\\Cool Notes\\x.bin");
    let links = [
        (format!("{menu}\\Cool.lnk"), exe),
        (format!("{menu}\\Help.lnk"), there),
        (
            format!("{desk}\\Else.lnk"),
            pc.path("Program Files\\Else\\else.exe"),
        ),
    ];
    let make: Vec<String> = links
        .iter()
        .map(|(at, to)| format!("$l=$s.CreateShortcut('{at}');$l.TargetPath='{to}';$l.Save()"))
        .collect();
    let script = format!("$s=New-Object -ComObject WScript.Shell;{}", make.join(";"));
    let made = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .output();
    assert!(made.unwrap().status.success());
    let (_, left) = pc.uninstall("Cool Notes");
    let all = [
        (Sort::Program, "Program Files/Cool Notes"),
        (Sort::Program, "home/Start Menu/Programs/Cool/Cool.lnk"),
    ];
    assert_eq!(pc.short(&left), want(&all));
}
