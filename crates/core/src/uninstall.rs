//! How an app can be uninstalled, and what it leaves behind.
//!
//! DiskLens never takes an app apart itself. It starts the app's own
//! uninstaller, or says where to find it. Once Windows no longer lists the app,
//! everything is sorted into apps twice, with and without it. What nobody else
//! has a claim to then is left over.

use crate::apps::{apps, its_own, key, names_of, Answers, App, How, Kind, Role, Spot};
use crate::clean::{join, reason_to_stay, split, straight};
use crate::installed::{Installed, Listed, Source};
use crate::places::{within, Places};
use crate::tree::Tree;
use crate::win::{self, Weight};
use crate::{list_folder, shortcut};

// ---- starting it ----

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// Its own uninstaller, and what Windows' list says to it.
    Own {
        program: String,
        words: String,
    },
    /// Only Windows' own list can do it.
    Windows,
    /// Its uninstaller is gone. Windows' older list offers to forget about it.
    Missing,
    Steam(String),
    Epic,
    /// Its maker says it has to stay.
    Stays,
}

pub fn way(a: &Installed, places: &Places) -> Way {
    match a.source {
        Source::Steam => {
            // Parts that Steam's games share are listed as if they were one.
            const COMMON: &str = "228980";
            let id = &a.steam_id;
            let game = !id.is_empty() && id != COMMON && id.bytes().all(|b| b.is_ascii_digit());
            return if game {
                Way::Steam(id.clone())
            } else {
                Way::Stays
            };
        }
        Source::Epic => return Way::Epic,
        Source::Store => return Way::Windows,
        Source::Windows => {}
    }
    if a.stays {
        return Way::Stays;
    }
    let tools = format!("{}\\System32", places.windows);
    if let (true, Listed::Windows { name, .. }) = (a.msi, &a.listed) {
        if is_product(name) {
            return Way::Own {
                program: format!("{tools}\\msiexec.exe"),
                words: format!("/X{name}"),
            };
        }
    }
    command(&a.remover, &tools, |p| std::path::Path::new(p).is_file())
}

/// Whether this sounds like something that other apps run on.
pub fn is_shared(name: &str) -> bool {
    const PARTS: &[&str] = &[
        "driver",
        "framework",
        "redistributable",
        "runtime",
        "sdk",
        "shared",
    ];
    let low = name.to_lowercase();
    let mut words = low.split(|c: char| !c.is_alphanumeric());
    words.any(|w| PARTS.contains(&w.strip_suffix('s').unwrap_or(w)))
}

fn is_product(text: &str) -> bool {
    let inner = text.strip_prefix('{').and_then(|t| t.strip_suffix('}'));
    inner.is_some_and(|t| t.len() == 36 && t.chars().all(|c| c.is_ascii_hexdigit() || c == '-'))
}

/// Takes `"C:\A b\un.exe" /x` apart. Many leave out the quotes, so then it is
/// the first program along the way that exists.
fn command(text: &str, tools: &str, exists: impl Fn(&str) -> bool) -> Way {
    const TOOLS: &[&str] = &["msiexec", "rundll32", "wscript", "cscript"];
    let text = text.trim();
    let whole = |p: &str| p.get(1..3) == Some(":\\");
    let (program, words) = match text.strip_prefix('"') {
        Some(rest) => {
            let (program, words) = rest.split_once('"').unwrap_or((rest, ""));
            (program.replace('/', "\\"), words)
        }
        None => {
            let low = text.to_ascii_lowercase();
            let ends = low.match_indices(".exe").map(|(at, _)| at + 4);
            let cuts = ends.filter(|&at| text[at..].chars().next().is_none_or(char::is_whitespace));
            let mut all = cuts.map(|at| (text[..at].replace('/', "\\"), &text[at..]));
            let first = all.clone().next();
            let real = all.find(|(p, _)| whole(p) && exists(p));
            let bare = || {
                let (p, words) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
                (p.to_string(), words)
            };
            real.or(first).unwrap_or_else(bare)
        }
    };
    let low = program.to_lowercase();
    let name = low.rsplit('\\').next().unwrap_or("");
    let name = name.strip_suffix(".exe").unwrap_or(name);
    let program = match whole(&program) {
        true => program,
        false if low.contains('\\') || !TOOLS.contains(&name) => return Way::Windows,
        false => format!("{tools}\\{name}.exe"),
    };
    // Something else than a program needs more than this to start.
    if !program.to_lowercase().ends_with(".exe") {
        return Way::Windows;
    }
    if !exists(&program) {
        return Way::Missing;
    }
    let mut words = words.trim().to_string();
    // `/I` opens a page where removing is one choice of three.
    if name == "msiexec" {
        let at = words.to_ascii_lowercase().find("/i{");
        if let Some(at) = at {
            words.replace_range(at..at + 2, "/X");
        }
    }
    Way::Own { program, words }
}

// ---- what is left ----

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Sort {
    /// What came with the app, its shortcuts and its temporary files.
    Program,
    /// Settings, sign-ins, and whatever else the app kept.
    Data,
    /// May hold things of others, so only for looking at.
    Unsure,
    /// Only an administrator can remove it.
    Admin,
    /// Documents and saved games. They stay.
    Yours,
}

/// Something an app left behind.
#[derive(Clone, Debug)]
pub struct Left {
    pub path: String,
    pub sort: Sort,
    /// Why it is not for clearing here, if that needs saying.
    pub why: &'static str,
    pub bytes: u64,
    pub files: u64,
    /// The drive and the file on it, so that nothing else is taken instead.
    id: (u32, u64),
}

const SHARED: &str = "Not sure that all of this came from the app. Look inside first.";
const OTHERS: &str = "Another app keeps something in here.";
const TOP: &str = "Windows or other apps need this folder.";
const ELSEWHERE: &str = "Kept outside the usual places. You may have put it there yourself.";

/// What `gone` left on the scanned drives, biggest first. `still` is everything
/// that is installed now.
pub fn left_behind(
    scans: &[(&str, &Tree)],
    places: &Places,
    answers: &Answers,
    gone: &Installed,
    still: &[Installed],
) -> Vec<Left> {
    let mut with = still.to_vec();
    with.push(gone.clone());
    let (before, now) = std::thread::scope(|t| {
        let before = t.spawn(|| apps(scans, places, &with, answers));
        let now = apps(scans, places, still, answers);
        (before.join().unwrap_or_default(), now)
    });
    let is_it = |i: &Installed| i.listed == gone.listed && i.name == gone.name;
    let app = before.iter().find(|a| a.items.iter().any(is_it));
    let alone = app.is_some_and(|a| a.items.iter().all(is_it));

    let mut found = Found::new(gone, still, places);
    for s in app.map_or(&[][..], |a| &a.spots) {
        let claim = claimed(&now, &s.path);
        // The user said so about an app by this name, and it is gone.
        let said = alone && s.how == How::You;
        if claim.is_none_or(|(a, _)| a.kind == Kind::Unknown) || said {
            let (sort, why) = match s.role {
                _ if holds_others(&now, &s.path) => (Sort::Unsure, OTHERS),
                Role::Yours => (Sort::Yours, ""),
                _ if s.how == How::You => (Sort::Data, ""),
                Role::Elsewhere => (Sort::Unsure, ELSEWHERE),
                // What was recorded can be any folder the user chose.
                Role::Program if !found.in_its_place(&s.path) => (Sort::Unsure, ELSEWHERE),
                _ if !s.own => (Sort::Unsure, SHARED),
                Role::Program => (Sort::Program, ""),
                Role::Data => (Sort::Data, ""),
            };
            found.add(s.path.clone(), sort, why);
        }
    }
    // Others of the same maker may have stayed. Its own folder still goes.
    for f in gone.folders.iter().filter_map(|f| its_own(f, places)) {
        if holds_others(&now, &f) || off_limits(&f, places, gone, still).is_some() {
            continue;
        }
        match found.named_after(&f) {
            true => found.add(f, Sort::Program, ""),
            false => found.add(f, Sort::Unsure, SHARED),
        }
    }
    found.temporary();
    found.shortcuts();
    let mut out = found.out;
    out.sort_by_key(|l| (l.sort, std::cmp::Reverse(l.bytes)));
    out
}

/// Whoever this very folder belongs to.
fn claimed<'a>(all: &'a [App], path: &str) -> Option<(&'a App, &'a Spot)> {
    let spots = all.iter().flat_map(|a| a.spots.iter().map(move |s| (a, s)));
    let mut mine = spots.filter(|(_, s)| s.path.eq_ignore_ascii_case(path));
    mine.next()
}

/// Whether an app that is still there keeps something inside this folder.
fn holds_others(all: &[App], path: &str) -> bool {
    let known = all.iter().filter(|a| a.kind != Kind::Unknown);
    known
        .flat_map(|a| &a.spots)
        .any(|s| within(&s.path, path) && !s.path.eq_ignore_ascii_case(path))
}

struct Found<'a> {
    gone: &'a Installed,
    still: &'a [Installed],
    places: &'a Places,
    names: Vec<String>,
    out: Vec<Left>,
}

impl<'a> Found<'a> {
    fn new(gone: &'a Installed, still: &'a [Installed], places: &'a Places) -> Self {
        Found {
            gone,
            still,
            places,
            names: names_of(gone),
            out: Vec::new(),
        }
    }

    fn named_after(&self, path: &str) -> bool {
        let name = split(path).map_or(String::new(), |p| key(p.1));
        name.len() >= 3 && self.names.contains(&name)
    }

    /// Where programs usually are, or in a folder of its own name.
    fn in_its_place(&self, path: &str) -> bool {
        let p = self.places;
        let usual = [&p.local, &p.roaming, &p.program_data];
        let usual = p.programs.iter().chain(usual);
        self.gone.source != Source::Windows
            || self.named_after(path)
            || usual.into_iter().any(|u| within(path, u))
    }

    /// Notes one thing down as it is now, unless it is gone or already covered.
    fn add(&mut self, path: String, sort: Sort, why: &'static str) {
        if straight(&path).is_err() {
            return;
        }
        let at = win::wide(&path);
        let Ok(seen) = win::look(&at) else { return };
        let (mut sort, mut why) = (sort, why);
        if sort != Sort::Yours {
            match off_limits(&path, self.places, self.gone, self.still) {
                // Such as the OneDrive folder.
                Some(TOP) => (sort, why) = (Sort::Yours, ""),
                Some(reason) => (sort, why) = (Sort::Unsure, reason),
                None if sort != Sort::Unsure && needs_admin(&at, seen.is_folder()) => {
                    (sort, why) = (Sort::Admin, "")
                }
                None => {}
            }
        }
        // An outer folder counts for everything inside it. But what is certain
        // says more than an uncertain folder around it.
        let sure = |s: Sort| s != Sort::Unsure;
        let covers = |a: &str, its: Sort, b: &str, other: Sort| {
            within(b, a) && sure(its) >= sure(other) || within(a, b) && sure(its) && !sure(other)
        };
        if (self.out.iter()).any(|l| covers(&l.path, l.sort, &path, sort)) {
            return;
        }
        self.out.retain(|l| !covers(&path, sort, &l.path, l.sort));
        let Weight { bytes, files, .. } = win::weight(&at);
        self.out.push(Left {
            path,
            sort,
            why,
            bytes,
            files,
            id: (seen.volume, seen.id),
        });
    }

    /// Its folders among the temporary files, and notes about its crashes.
    fn temporary(&mut self) {
        let (temp, dumps) = (
            self.places.temp.clone(),
            join(&self.places.local, "CrashDumps"),
        );
        for name in names_in(&temp) {
            let path = join(&temp, &name);
            if self.named_after(&path) {
                self.add(path, Sort::Program, "");
            }
        }
        for name in names_in(&dumps) {
            // `cool.exe.1234.dmp`
            let low = name.to_lowercase();
            let of = low.split_once(".exe.").map(|p| key(p.0));
            let mine = of.is_some_and(|k| k.len() >= 3 && self.names.contains(&k));
            if mine && low.ends_with(".dmp") {
                self.add(join(&dumps, &name), Sort::Program, "");
            }
        }
    }

    /// Shortcuts that lead to where the app was.
    fn shortcuts(&mut self) {
        let folders = self.gone.folders.iter();
        let was: Vec<String> = folders.filter_map(|f| its_own(f, self.places)).collect();
        let Some(reader) = shortcut::Reader::new().filter(|_| !was.is_empty()) else {
            return;
        };
        for shelf in &self.places.shortcuts {
            let mut stack = vec![(shelf.clone(), 0)];
            while let Some((at, deep)) = stack.pop() {
                for name in names_in(&at) {
                    let path = join(&at, &name);
                    if !name.to_lowercase().ends_with(".lnk") {
                        let folder = win::is_link(&win::wide(&path)) == Some(false)
                            && std::path::Path::new(&path).is_dir();
                        if folder && deep < 3 && shelf.ends_with("Programs") {
                            stack.push((path, deep + 1));
                        }
                        continue;
                    }
                    let dead = reader.target(&path).is_some_and(|to| {
                        was.iter().any(|f| within(&to, f))
                            && win::look(&win::wide(&to)).err() == Some(win::OpenError::Gone)
                    });
                    if dead {
                        self.add(path, Sort::Program, "");
                    }
                }
            }
        }
    }
}

/// Whether only an administrator may remove this. Looks at the first few
/// hundred things in it, since who may do what is nearly always the same all
/// the way down. Windows has the last word when it is moved.
fn needs_admin(path: &[u16], folder: bool) -> bool {
    const ENOUGH: usize = 400;
    let mut all = vec![(path.to_vec(), folder)];
    let mut buf = win::ListBuffer::default();
    let mut at = 0;
    while let Some((path, folder)) = all.get(at).cloned() {
        let denied = Some(win::OpenError::Denied);
        if win::may_delete(&path).err() == denied {
            return true;
        }
        if folder && all.len() < ENOUGH {
            let looked = win::open_dir(&path).and_then(|dir| {
                win::list(&dir, &mut buf, |e| {
                    if all.len() < ENOUGH {
                        all.push((win::join(&path, e.name), e.is_dir() && !e.is_link()));
                    }
                })
            });
            if looked.err() == denied {
                return true;
            }
        }
        at += 1;
    }
    false
}

fn names_in(folder: &str) -> Vec<String> {
    let all = list_folder(&win::wide(folder)).unwrap_or_default();
    all.into_iter()
        .filter(|e| !e.is_link)
        .map(|e| e.name)
        .collect()
}

/// Why nothing here may go as leftovers, whatever else is known about it.
fn off_limits(
    path: &str,
    p: &Places,
    gone: &Installed,
    still: &[Installed],
) -> Option<&'static str> {
    let home = |name: &str| format!("{}\\{name}", p.home);
    let mut kept: Vec<String> = [
        &p.home,
        &p.local,
        &p.roaming,
        &p.program_data,
        &p.temp,
        &p.documents,
        &p.saved_games,
    ]
    .map(String::clone)
    .to_vec();
    kept.extend(
        [
            "Desktop",
            "Downloads",
            "Pictures",
            "Music",
            "Videos",
            "OneDrive",
        ]
        .map(home),
    );
    kept.push(home("AppData\\LocalLow"));
    kept.extend(["Programs", "Packages", "CrashDumps"].map(|n| join(&p.local, n)));
    kept.extend(p.programs.iter().chain(&p.shortcuts).cloned());
    kept.retain(|k| !k.is_empty());
    if path.len() <= 3 || within(path, &p.windows) || kept.iter().any(|k| within(k, path)) {
        return Some(TOP);
    }
    // Games are kept inside Steam's own folder.
    let game = gone.source != Source::Windows && gone.folders.iter().any(|f| same(f, path));
    let others = still.iter().flat_map(|a| &a.folders);
    let mut others = others
        .map(|f| f.trim_end_matches('\\'))
        .filter(|f| f.len() > 3);
    let held =
        others.any(|f| within(f, path) || !game && within(path, f) && its_own(f, p).is_some());
    held.then_some(OTHERS)
}

fn same(a: &str, b: &str) -> bool {
    a.trim_end_matches('\\').eq_ignore_ascii_case(b)
}

/// The last look before one of these moves. Any doubt is an error.
pub fn ready(
    l: &Left,
    gone: &Installed,
    still: &[Installed],
    places: &Places,
) -> Result<(), String> {
    if !matches!(l.sort, Sort::Program | Sort::Data) {
        return Err("It is only listed for you to look at.".into());
    }
    if gone.listed.is_there() {
        return Err("The app is installed again, so this was left alone.".into());
    }
    straight(&l.path)?;
    let seen = win::look(&win::wide(&l.path)).map_err(|_| "It is already gone.")?;
    if (seen.volume, seen.id) != l.id {
        return Err("It was replaced in the meantime, so it was left alone.".into());
    }
    if let Some(why) = off_limits(&l.path, places, gone, still) {
        return Err(why.into());
    }
    match seen.is_folder().then(|| reason_to_stay(&l.path, true)) {
        Some(Some(why)) => Err(why.into()),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_uninstall_commands_apart() {
        let real = [
            r"C:\A b\un.exe",
            r"C:\old.exe.d\Un Me.exe",
            r"C:\W\msiexec.exe",
            r"C:\W\rundll32.exe",
        ];
        let way = |text: &str| command(text, r"C:\W", |p| real.contains(&p));
        let own = |program: &str, words: &str| Way::Own {
            program: program.into(),
            words: words.into(),
        };
        for text in [
            r#""C:\A b\un.exe" /S"#,
            r"C:\A b\un.exe /S",
            "C:/A b/un.exe  /S ",
        ] {
            assert_eq!(way(text), own(r"C:\A b\un.exe", "/S"), "{text}");
        }
        assert_eq!(way(r"C:\A b\un.exe"), own(r"C:\A b\un.exe", ""));
        assert_eq!(
            way(r"C:\old.exe.d\Un Me.exe --all"),
            own(r"C:\old.exe.d\Un Me.exe", "--all")
        );
        for text in [
            "MsiExec.exe /I{1-2} Q=1",
            "msiexec /i{1-2} Q=1",
            "MsiExec.exe /X{1-2} Q=1",
        ] {
            assert_eq!(way(text), own(r"C:\W\msiexec.exe", "/X{1-2} Q=1"), "{text}");
        }
        assert_eq!(
            way(r#"RunDll32.exe "C:\N\x.dll",Go {1}"#),
            own(r"C:\W\rundll32.exe", r#""C:\N\x.dll",Go {1}"#)
        );
        assert_eq!(way(r#""C:\Gone\un.exe" /S"#), Way::Missing);
        assert_eq!(way(r"C:\Gone away\un.exe /S"), Way::Missing);
        for text in [
            "",
            "winget uninstall x",
            r"..\un.exe",
            r#""C:\A\un.cmd""#,
            r"\\pc\un.exe",
        ] {
            assert_eq!(way(text), Way::Windows, "{text}");
        }
        for name in [
            "Microsoft Visual C++ 2012 Redistributable (x64)",
            "NVIDIA Graphics Driver 621.47",
            "Intel(R) C++ Redistributables on Intel(R) 64",
        ] {
            assert!(is_shared(name), "{name}");
        }
        assert!(!is_shared("Driver4VR") && !is_shared("Firefox"));
        assert!(is_product("{01234567-89ab-cdef-0123-456789abcdef}") && !is_product("{x}"));
    }
}
