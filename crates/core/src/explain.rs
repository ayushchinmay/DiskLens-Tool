//! Answers "what is taking up my space?" in plain words: walks past folders
//! that only hold other folders, and describes the big things it lands on.

use crate::clean::path_now;
use crate::places::{within, Places};
use crate::tree::{DirId, Tree, LINK};

pub const WORTH_SHOWING: u64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Windows,
    Program,
    Game,
    AppData,
    VirtualDisk,
    Media,
    Models,
    Yours,
}

#[derive(Clone, Debug)]
pub struct Thing {
    pub name: String,
    pub path: String,
    pub is_file: bool,
    pub bytes: u64,
    pub kind: Kind,
    /// What it is.
    pub what: String,
    /// What can be done about it.
    pub advice: String,
    /// The biggest folders inside, to show where the space really is.
    pub inside: Vec<(String, u64)>,
    /// Last change inside, in Windows file time.
    pub newest: i64,
}

/// The biggest recognisable things on a drive, biggest first.
pub fn explain(tree: &Tree, root: &str, places: &Places) -> Vec<Thing> {
    walk(tree, root, places, 0)
}

/// The same, starting from a folder.
pub fn explain_below(tree: &Tree, root: &str, places: &Places, folder: &str) -> Vec<Thing> {
    crate::clean::lookup(tree, root, folder)
        .map_or_else(Vec::new, |id| walk(tree, root, places, id))
}

fn walk(tree: &Tree, root: &str, places: &Places, from: DirId) -> Vec<Thing> {
    let mut out = Vec::new();
    let mut stack = vec![from];
    while let Some(at) = stack.pop() {
        // Loose big files in a folder we are walking through.
        for &f in tree.child_files(at) {
            let f = &tree.files[f as usize];
            if f.bytes < WORTH_SHOWING {
                break;
            }
            let name = tree.name_text(f.name);
            let stem = name.rsplit_once('.').map_or("", |n| n.0).to_lowercase();
            let unpacked = category(&name.to_lowercase()) == Some("installers and archives")
                && tree
                    .child_dirs(at)
                    .iter()
                    .any(|&c| tree.name_text(tree.dirs[c as usize].name).to_lowercase() == stem);
            let mut thing = file(name, &path_now(tree, at, root), f.bytes, f.modified);
            if unpacked {
                thing.what =
                    "An archive with an unpacked folder of the same name beside it.".into();
                thing.advice =
                    "You may not need both. Check that the folder is complete first.".into();
            }
            out.push(thing);
        }
        for &c in tree.child_dirs(at) {
            let d = &tree.dirs[c as usize];
            if d.total_bytes < WORTH_SHOWING {
                break;
            }
            if d.flags & LINK != 0 {
                continue;
            }
            let path = path_now(tree, c, root);
            if is_shelf(&path, places) || worth_opening(tree, c, &path, places) {
                stack.push(c);
            } else {
                out.push(folder(tree, c, path, places));
            }
        }
    }
    out.sort_by_key(|t| std::cmp::Reverse(t.bytes));
    out
}

/// Folders that only exist to hold unrelated things.
pub(crate) fn is_shelf(path: &str, p: &Places) -> bool {
    const NAMES: &[&str] = &[
        "users",
        "steamlibrary",
        "steamapps",
        "common",
        "epic games",
        "xboxgames",
        "games",
        "documents",
        "desktop",
        "onedrive",
        "projects",
        "programming",
        "packages",
        "programs",
    ];
    let same = |b: &str| !b.is_empty() && path.eq_ignore_ascii_case(b);
    let name = path.rsplit('\\').next().unwrap_or("").to_lowercase();
    let users = path.len() > 3 && path[3..].eq_ignore_ascii_case("users");
    let account = path
        .get(3..9)
        .is_some_and(|s| s.eq_ignore_ascii_case("users\\"))
        && !path[9..].contains('\\');
    users
        || account
        || [&p.home, &p.local, &p.roaming, &p.program_data]
            .iter()
            .any(|b| same(b))
        || p.programs.iter().any(|b| same(b))
        || same(&format!("{}\\AppData", p.home))
        || same(&format!("{}\\AppData\\LocalLow", p.home))
        || (NAMES.contains(&name.as_str()) && !within(path, &p.windows))
}

/// A big folder of the user's own that holds several different things says
/// little as one line, so look inside until the parts mean something.
fn worth_opening(tree: &Tree, id: DirId, path: &str, p: &Places) -> bool {
    const BIG: u64 = 10 << 30;
    let d = &tree.dirs[id as usize];
    let biggest = tree
        .child_dirs(id)
        .first()
        .map_or(0, |&c| tree.dirs[c as usize].total_bytes);
    let name = tree.name_text(d.name).to_lowercase();
    d.total_bytes >= BIG
        && !wasteful(tree, id)
        && biggest >= WORTH_SHOWING
        && !is_program(tree, id)
        && !["site-packages", "node_modules", "lib"].contains(&name.as_str())
        && kind_of(path, p) == Kind::Yours
        && contents(tree, id).is_none_or(|m| m.share < 0.8)
}

/// A lot of the space is lost to block rounding. Happens on USB drives, where
/// each tiny file can take up 1 MB.
fn wasteful(tree: &Tree, id: DirId) -> bool {
    let d = &tree.dirs[id as usize];
    d.total_waste >= 2 << 30 && d.total_waste >= d.total_bytes / 4
}

/// Programs unpacked outside Program Files keep an .exe and .dll at the top.
fn is_program(tree: &Tree, id: DirId) -> bool {
    let has = |end: &str| {
        tree.child_files(id).iter().any(|&f| {
            tree.name_text(tree.files[f as usize].name)
                .to_lowercase()
                .ends_with(end)
        })
    };
    has(".exe") && has(".dll")
}

/// What a folder's place on the drive says about it.
fn kind_of(path: &str, p: &Places) -> Kind {
    let lower = path.to_lowercase();
    let name = lower.rsplit('\\').next().unwrap_or("");
    let game = [
        "\\steamapps\\common\\",
        "\\steamapps\\workshop",
        "\\epic games\\",
        "\\xboxgames\\",
    ];
    let own = ["$recycle.bin", "system volume information"];
    if within(path, &p.windows) || own.contains(&name) {
        Kind::Windows
    } else if game.iter().any(|g| lower.contains(g)) {
        Kind::Game
    } else if p.programs.iter().any(|b| within(path, b)) {
        Kind::Program
    } else if [&p.program_data, &p.local, &p.roaming]
        .iter()
        .any(|b| within(path, b))
        || lower.contains("\\appdata\\")
        || (name.starts_with('.')
            && path.len() == p.home.len() + 1 + name.len()
            && within(path, &p.home))
    {
        Kind::AppData
    } else {
        Kind::Yours
    }
}

/// Folders people often wonder about: name, what it is, what to do.
const WELL_KNOWN: &[(&str, &str, &str)] = &[
    (
        "windowsapps",
        "Apps from the Microsoft Store.",
        "Uninstall the ones you don't use in Settings, Apps.",
    ),
    (
        "$recycle.bin",
        "Things you deleted that are still in the Recycle Bin.",
        "Empty the Recycle Bin to get this space back.",
    ),
    // Only an administrator's scan can see into it.
    (
        "system volume information",
        "Restore points. They also keep old copies of files you changed or deleted.",
        "Windows' System Protection settings can shrink them or remove old ones.",
    ),
    (
        "plex media server",
        "Posters, previews and the library database that Plex keeps.",
        "In Plex, turn off video preview thumbnails, then use Clean Bundles.",
    ),
    (
        ".codex",
        "Past sessions and working files kept by OpenAI Codex.",
        "Archive or delete old sessions in Codex.",
    ),
    (
        ".platformio",
        "Compilers and board support for PlatformIO.",
        "Run 'pio system prune' to clear unused packages.",
    ),
    (
        "arduino15",
        "Boards and compilers for the Arduino IDE.",
        "Remove boards you don't use in Boards Manager.",
    ),
    (
        "miniconda3",
        "Conda and its Python environments.",
        "Run 'conda clean --all' and remove environments you don't use.",
    ),
    (
        "anaconda3",
        "Conda and its Python environments.",
        "Run 'conda clean --all' and remove environments you don't use.",
    ),
    (
        ".ollama",
        "AI models downloaded by Ollama.",
        "Run 'ollama list', then 'ollama rm' on models you don't use.",
    ),
    (
        "workshop",
        "Steam Workshop items you subscribed to.",
        "Unsubscribe in Steam and it removes them.",
    ),
];

/// What a folder is and what to do about it, only where that says more than
/// "an app's files".
pub fn tip(tree: &Tree, root: &str, path: &str) -> Option<(String, String)> {
    let id = crate::clean::lookup(tree, root, path)?;
    let low = path.to_lowercase();
    let name = if low.contains("\\steamapps\\workshop\\") {
        "workshop"
    } else {
        low.rsplit('\\').next()?
    };
    if let Some((_, what, advice)) = WELL_KNOWN.iter().find(|w| w.0 == name) {
        return Some(((*what).into(), (*advice).into()));
    }
    match contents(tree, id)?.kind {
        // Docker may keep its disk further inside, but that is its own folder.
        "virtual disks" => Some(virtual_disk(name.contains("docker"))),
        "AI model files" => Some(("Mostly AI models.".into(), MODELS.into())),
        _ => None,
    }
}

/// What any one folder or file is and what to do about it, in few words. Either
/// part is empty when there is nothing particular to say.
pub fn about(tree: &Tree, root: &str, path: &str, p: &Places) -> Option<(String, String)> {
    // Advice that fits everything of a kind helps nobody, so it is left out.
    let both = |t: Thing| {
        let plain = |s: String, dull: &[&str]| match dull.iter().any(|d| s.starts_with(d)) {
            true => String::new(),
            false => s,
        };
        let advice = [
            "Only you can",
            "Leave it alone",
            "Don't delete",
            "If you",
            "Look for",
        ];
        let what = [
            "A single large",
            "Files an app",
            "Shared files",
            "An installed",
        ];
        (plain(t.what, &what), plain(t.advice, &advice))
    };
    if let Some(id) = crate::clean::lookup(tree, root, path).filter(|&id| id != 0) {
        let plain = is_shelf(path, p).then(|| shelf(path, p)).flatten();
        return Some(plain.unwrap_or_else(|| both(folder(tree, id, path.into(), p))));
    }
    let (up, name) = crate::clean::split(path)?;
    let low = name.to_lowercase();
    let own_story = low.ends_with(".sys") || category(&low) == Some("virtual disks");
    if own_story || kind_of(path, p) == Kind::Yours {
        return Some(both(file(name.into(), up, 0, 0)));
    }
    // A file of Windows or of an app is part of the folder it is in.
    about(tree, root, up, p)
}

/// The same for folders that only hold other things.
fn shelf(path: &str, p: &Places) -> Option<(String, String)> {
    let same = |b: &str| !b.is_empty() && path.eq_ignore_ascii_case(b);
    let low = path.to_lowercase();
    let text = if low.ends_with(":\\users") {
        "Everyone's files and app settings on this PC."
    } else if same(&p.home) {
        "Your own files, and the settings and caches of your apps."
    } else if low.contains("\\appdata\\local\\packages") {
        "Settings and data of apps from the Microsoft Store."
    } else if low.contains("\\appdata") {
        "Where apps keep settings, downloads and caches for you."
    } else if same(&p.program_data) {
        "Files that installed programs share between users."
    } else if p.programs.iter().any(|b| same(b)) {
        "Where installed programs are kept."
    } else if low.contains("\\steamapps") || low.ends_with("\\steamlibrary") {
        "Games installed by Steam."
    } else {
        return None;
    };
    Some((text.into(), String::new()))
}

const MODELS: &str = "Delete models you no longer use, or move them to a drive with more room.";

fn virtual_disk(docker: bool) -> (String, String) {
    let (who, advice) = if docker {
        ("Docker", "Remove unused images and volumes in Docker first, then compact the disk. Deleting the file loses everything in it.")
    } else {
        (
            "a virtual machine or WSL",
            "Clean up inside it, then compact it. Deleting the file loses everything in it.",
        )
    };
    let what = format!(
        "A virtual disk used by {who}. It grows as it is used and does not shrink by itself."
    );
    (what, advice.into())
}

fn folder(tree: &Tree, id: DirId, path: String, p: &Places) -> Thing {
    let d = &tree.dirs[id as usize];
    let name = tree.name_text(d.name);
    let lower = path.to_lowercase();
    let mix = contents(tree, id);
    let steam = lower.contains("\\steamapps\\");
    let place = kind_of(&path, p);
    let well_known = WELL_KNOWN.iter().find(|w| w.0 == name.to_lowercase());
    let (kind, what, advice): (_, String, String) = if within(&path, &p.temp) {
        (
            Kind::AppData,
            "Temporary files that apps leave behind.".into(),
            "The old ones are listed under Free up space. The rest was used in the last week."
                .into(),
        )
    } else if let Some((_, what, advice)) = well_known {
        (place, (*what).into(), (*advice).into())
    } else if place == Kind::Windows {
        (
            Kind::Windows,
            "Windows itself.".into(),
            "Leave it alone. Windows' own storage settings can remove old updates.".into(),
        )
    } else if let Some(Mix {
        kind: "virtual disks",
        ..
    }) = mix
    {
        let docker = tree.below(id).any(|c| {
            tree.name_text(tree.dirs[c as usize].name)
                .to_lowercase()
                .contains("docker")
        });
        let (what, advice) = virtual_disk(docker);
        (Kind::VirtualDisk, what, advice)
    } else if place == Kind::Game {
        let shop = if steam {
            "Steam"
        } else if lower.contains("\\epic games\\") {
            "the Epic Games Launcher"
        } else {
            "the Xbox app"
        };
        (
            Kind::Game,
            format!("A game installed by {shop}."),
            format!("If you've finished with it, uninstall it in {shop}."),
        )
    } else if place == Kind::Program {
        (
            Kind::Program,
            "An installed program.".into(),
            "If you don't use it, uninstall it in Settings, Apps.".into(),
        )
    } else if within(&path, &p.program_data) {
        (
            Kind::AppData,
            "Shared files for an installed program.".into(),
            "Don't delete it by hand. It goes when you uninstall the program.".into(),
        )
    } else if [&p.local, &p.roaming].iter().any(|b| within(&path, b))
        || lower.contains("\\appdata\\")
    {
        (
            Kind::AppData,
            "Files an app keeps for you, such as settings, downloads and caches.".into(),
            "Look for a storage or cache option in the app.".into(),
        )
    } else if name.starts_with('.') {
        (
            Kind::AppData,
            "Files a developer tool keeps in your user folder.".into(),
            "Anything here that can safely go is listed under Free up space.".into(),
        )
    } else {
        let what = match &mix {
            _ if is_program(tree, id) => "A program kept in its own folder.".into(),
            Some(m) if m.share >= 0.5 => format!("Your folder, mostly {}.", m.kind),
            _ => match main_type(tree, id) {
                Some(end) => format!("Your folder, mostly .{end} files."),
                None => "Your folder, with a mix of files.".into(),
            },
        };
        let advice = match &mix {
            Some(Mix {
                kind: "AI model files",
                ..
            }) => MODELS,
            Some(Mix {
                kind: "installers and archives",
                ..
            }) => "Often safe to clear once things are installed or unpacked. Check first.",
            _ => {
                "Only you can say if it's needed. Moving it to another drive also frees space here."
            }
        };
        let kind = match &mix {
            Some(m) if !is_program(tree, id) => kind_of_files(m.kind),
            _ => Kind::Yours,
        };
        (kind, what, advice.into())
    };
    let inside = tree
        .child_dirs(id)
        .iter()
        .take(3)
        .map(|&c| &tree.dirs[c as usize])
        .filter(|c| c.total_bytes >= d.total_bytes / 20)
        .map(|c| (tree.name_text(c.name), c.total_bytes))
        .collect();
    let (what, advice) = if wasteful(tree, id) {
        let gb = |b: u64| format!("{:.0} GB", b as f64 / (1u64 << 30) as f64);
        let each = d.total_waste / d.total_files.max(1) / 1024;
        (
            format!("{what} Its files only hold {}. The other {} is lost because this drive rounds every file up, by about {each} KB each here.", gb(d.total_bytes.saturating_sub(d.total_waste)), gb(d.total_waste)),
            "Move it to one of your NTFS drives and most of the lost space comes back.".into(),
        )
    } else {
        (what, advice)
    };
    Thing {
        inside,
        name,
        path,
        is_file: false,
        bytes: d.total_bytes,
        kind,
        what,
        advice,
        newest: d.newest,
    }
}

fn file(name: String, folder: &str, bytes: u64, newest: i64) -> Thing {
    let (kind, what, advice) = match name.to_lowercase().as_str() {
        "pagefile.sys" | "swapfile.sys" => (
            Kind::Windows,
            "Extra memory that Windows keeps on disk.",
            "Leave it alone. Windows manages its size.",
        ),
        "hiberfil.sys" => (
            Kind::Windows,
            "Where Windows saves your session when it hibernates.",
            "Leave it alone unless you turn hibernation off.",
        ),
        n => match category(n) {
            Some("virtual disks") => (
                Kind::VirtualDisk,
                "A virtual disk.",
                "Deleting it loses everything stored in it.",
            ),
            c => (
                c.map_or(Kind::Yours, kind_of_files),
                match c {
                    Some("AI model files") => "An AI model.",
                    Some("videos") => "A video.",
                    Some("pictures") => "A picture.",
                    Some("music and sound") => "A sound file.",
                    Some("installers and archives") => "An installer or an archive.",
                    _ => "A single large file.",
                },
                "Only you can say if it's needed.",
            ),
        },
    };
    Thing {
        path: crate::clean::join(folder, &name),
        name,
        is_file: true,
        bytes,
        kind,
        what: what.into(),
        advice: advice.into(),
        inside: Vec::new(),
        newest,
    }
}

fn kind_of_files(category: &str) -> Kind {
    match category {
        "videos" | "pictures" | "music and sound" => Kind::Media,
        "AI model files" => Kind::Models,
        _ => Kind::Yours,
    }
}

struct Mix {
    kind: &'static str,
    share: f64,
}

/// The type of file that takes up most of a folder, judged by its big files.
fn contents(tree: &Tree, id: DirId) -> Option<Mix> {
    let mut sums: Vec<(&'static str, u64)> = Vec::new();
    for d in tree.below(id) {
        for &f in tree.child_files(d) {
            let f = &tree.files[f as usize];
            if let Some(c) = category(&tree.name_text(f.name).to_lowercase()) {
                match sums.iter_mut().find(|s| s.0 == c) {
                    Some(s) => s.1 += f.bytes,
                    None => sums.push((c, f.bytes)),
                }
            }
        }
    }
    let (kind, bytes) = sums.into_iter().max_by_key(|s| s.1)?;
    let share = bytes as f64 / tree.dirs[id as usize].total_bytes.max(1) as f64;
    (share >= 0.5).then_some(Mix { kind, share })
}

/// The ending that most of a folder's space has, for types not known here.
fn main_type(tree: &Tree, id: DirId) -> Option<String> {
    let mut sums = std::collections::HashMap::new();
    for d in tree.below(id) {
        for &f in tree.child_files(d) {
            let f = &tree.files[f as usize];
            if let Some((_, end)) = tree.name_text(f.name).rsplit_once('.') {
                *sums.entry(end.to_lowercase()).or_insert(0) += f.bytes;
            }
        }
    }
    let (end, bytes) = sums.into_iter().max_by_key(|s| s.1)?;
    let plain = end.len() <= 12 && end.chars().all(|c| c.is_ascii_alphanumeric());
    (plain && bytes >= tree.dirs[id as usize].total_bytes / 2).then_some(end)
}

fn category(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1 {
        "safetensors" | "gguf" | "ckpt" | "pt" | "pth" | "onnx" => "AI model files",
        "mp4" | "mkv" | "mov" | "avi" | "webm" | "m4v" | "wmv" => "videos",
        "jpg" | "jpeg" | "png" | "heic" | "webp" | "bmp" | "raf" | "orf" | "rw2" | "cr2"
        | "cr3" | "nef" | "arw" | "dng" | "tif" | "tiff" | "psd" => "pictures",
        "mp3" | "wav" | "flac" | "m4a" => "music and sound",
        "zip" | "rar" | "7z" | "iso" | "exe" | "msi" | "gz" | "tar" => "installers and archives",
        "vhdx" | "vhd" | "vmdk" | "vdi" | "qcow2" => "virtual disks",
        _ => return None,
    })
}
