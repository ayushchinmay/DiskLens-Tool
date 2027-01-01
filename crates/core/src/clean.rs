//! Works out what can go. Every suggestion needs positive proof: a known cache
//! location, or a build folder sitting in a real project. Anything without
//! proof is never suggested, however big or old it is. Neither is a cache that
//! remembers who is signed in, or one its maker says to leave alone.
//!
//! [`find`] makes suggestions from a saved scan. [`targets`] checks the same
//! rule again on the live disk just before anything is moved.

use crate::places::{within, Places};
use crate::scan::{list_folder, Entry};
use crate::tree::{DirId, Tree, LINK};
use crate::win;
use std::path::Path;

/// Temporary files used more recently than this are left alone.
pub const TEMP_DAYS: i64 = 7;
const DAY: i64 = 864_000_000_000;
const MB: u64 = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Group {
    Temp,
    /// Copies of websites kept by browsers.
    Web,
    /// Graphics data prepared for games.
    Games,
    /// What other apps keep to open faster.
    Apps,
    /// Packages that coding tools have already installed from.
    Downloads,
    /// Build folders in the user's own projects.
    Project,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Safety {
    /// Everything keeps working, and nobody has to do anything to get it back.
    Safe,
    /// A project needs a build or a download before it runs again.
    Rebuild,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rule {
    Temp,
    /// Row in [`KNOWN`].
    Known(usize),
    /// The pure cache folders of a browser, or of an app that has one inside.
    Browser,
    Steam,
    /// Row in [`JUNK`].
    Junk(usize),
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub path: String,
    pub title: String,
    pub group: Group,
    pub safety: Safety,
    pub why: String,
    /// An app that has to be closed first, or empty.
    pub close: &'static str,
    pub bytes: u64,
    pub files: u64,
    /// Only an administrator can remove it, so it is shown but never moved.
    pub admin: bool,
    /// Days since the project around it last changed.
    pub idle_days: Option<i64>,
    pub file_id: u64,
    pub rule: Rule,
}

// ---- known caches ----

#[derive(Clone, Copy)]
enum Base {
    Home,
    Local,
    Roaming,
    ProgramData,
}

pub struct Known {
    base: Base,
    rel: &'static str,
    /// A setting that moves it, and the folder below that.
    moved: Option<(&'static str, &'static str)>,
    title: &'static str,
    group: Group,
    safety: Safety,
    why: &'static str,
    close: &'static str,
    /// Its files do not need each other, so what is free can go while an app
    /// holds on to the rest.
    loose: bool,
}

/// Settings looked up for [`Known::moved`].
pub const SETTINGS: &[&str] = &[
    "HF_HOME",
    "TORCH_HOME",
    "PIP_CACHE_DIR",
    "UV_CACHE_DIR",
    "NPM_CONFIG_CACHE",
    "NUGET_PACKAGES",
    "CARGO_HOME",
    "GRADLE_USER_HOME",
    "OLLAMA_MODELS",
];

const fn known(
    base: Base,
    rel: &'static str,
    title: &'static str,
    group: Group,
    safety: Safety,
    why: &'static str,
) -> Known {
    Known {
        base,
        rel,
        moved: None,
        title,
        group,
        safety,
        why,
        close: "",
        loose: false,
    }
}
const fn loose(mut k: Known) -> Known {
    k.loose = true;
    k
}
const fn moved(mut k: Known, setting: &'static str, rel: &'static str) -> Known {
    k.moved = Some((setting, rel));
    k
}
const fn close(mut k: Known, app: &'static str) -> Known {
    k.close = app;
    k
}

use Base::*;
use Group::{Apps, Downloads, Games};
use Safety::{Rebuild, Safe};

const AGAIN: &str = "What you installed stays. Only new installs download again.";
const SHADERS: &str = "Graphics data that games make again. The first start can be slow.";
const APP: &str = "Copies kept to open faster. The app makes them again.";

pub const KNOWN: &[Known] = &[
    moved(
        known(Local, "npm-cache\\_cacache", "npm downloads", Downloads, Safe, AGAIN),
        "NPM_CONFIG_CACHE",
        "_cacache",
    ),
    known(
        Roaming,
        "npm-cache\\_cacache",
        "npm downloads (old location)",
        Downloads,
        Safe,
        AGAIN,
    ),
    moved(
        known(Local, "pip\\cache", "pip downloads", Downloads, Safe, AGAIN),
        "PIP_CACHE_DIR",
        "",
    ),
    known(
        Local,
        "Yarn\\Cache",
        "Yarn downloads",
        Downloads,
        Safe,
        AGAIN,
    ),
    known(
        Home,
        ".bun\\install\\cache",
        "Bun downloads",
        Downloads,
        Safe,
        AGAIN,
    ),
    known(
        Local,
        "go-build",
        "Go build cache",
        Downloads,
        Safe,
        "Go makes this again when you build.",
    ),
    known(
        Local,
        "NuGet\\v3-cache",
        "NuGet web cache",
        Downloads,
        Safe,
        AGAIN,
    ),
    known(
        Local,
        "electron\\Cache",
        "Electron downloads",
        Downloads,
        Safe,
        AGAIN,
    ),
    known(
        Local,
        "electron-builder\\Cache",
        "Electron Builder downloads",
        Downloads,
        Safe,
        AGAIN,
    ),
    moved(
        known(
            Home,
            ".nuget\\packages",
            "NuGet packages",
            Downloads,
            Rebuild,
            "The next .NET build downloads these again.",
        ),
        "NUGET_PACKAGES",
        "",
    ),
    moved(
        known(
            Home,
            ".cargo\\registry",
            "Rust packages",
            Downloads,
            Rebuild,
            "The next Rust build downloads these again.",
        ),
        "CARGO_HOME",
        "registry",
    ),
    moved(
        known(
            Home,
            ".gradle\\caches",
            "Gradle cache",
            Downloads,
            Rebuild,
            "The next Android or Java build downloads these again and is slow once.",
        ),
        "GRADLE_USER_HOME",
        "caches",
    ),
    known(
        Home,
        "go\\pkg\\mod",
        "Go modules",
        Downloads,
        Rebuild,
        "The next Go build downloads these again.",
    ),
    moved(
        known(
            Home,
            ".cache\\torch\\hub",
            "PyTorch models",
            Downloads,
            Rebuild,
            "Programs that use these AI models download them again.",
        ),
        "TORCH_HOME",
        "hub",
    ),
    loose(known(
        Local,
        "NVIDIA\\DXCache",
        "NVIDIA shader cache",
        Games,
        Safe,
        SHADERS,
    )),
    loose(known(
        Local,
        "NVIDIA\\GLCache",
        "NVIDIA OpenGL cache",
        Games,
        Safe,
        SHADERS,
    )),
    loose(known(
        Local,
        "AMD\\DxCache",
        "AMD shader cache",
        Games,
        Safe,
        SHADERS,
    )),
    loose(known(
        Local,
        "D3DSCache",
        "DirectX shader cache",
        Games,
        Safe,
        SHADERS,
    )),
    known(
        ProgramData,
        "NVIDIA Corporation\\Downloader",
        "Old NVIDIA driver downloads",
        Apps,
        Safe,
        "Installers left over from driver updates.",
    ),
    known(
        Local,
        "CrashDumps",
        "Crash reports",
        Apps,
        Safe,
        "Notes about apps that crashed. Only useful to whoever is fixing one. They don't come back.",
    ),
    close(
        known(
            Local,
            "Microsoft\\vscode-cpptools\\ipch",
            "C++ helper files for VS Code",
            Apps,
            Safe,
            "VS Code makes these again when you open a C++ project.",
        ),
        "VS Code",
    ),
    close(
        known(
            Roaming,
            "Adobe\\Common\\Media Cache Files",
            "Adobe media cache",
            Apps,
            Safe,
            "Premiere and After Effects make this again when you open a project.",
        ),
        "Adobe apps",
    ),
    close(
        known(Roaming, "discord\\Cache", "Discord cache", Apps, Safe, APP),
        "Discord",
    ),
    close(
        known(Roaming, "Slack\\Cache", "Slack cache", Apps, Safe, APP),
        "Slack",
    ),
    close(
        known(
            Roaming,
            "Code\\CachedData",
            "VS Code cached data",
            Apps,
            Safe,
            APP,
        ),
        "VS Code",
    ),
    close(
        known(
            Roaming,
            "Code\\CachedExtensionVSIXs",
            "VS Code extension downloads",
            Apps,
            Safe,
            APP,
        ),
        "VS Code",
    ),
    close(
        known(
            Roaming,
            "Cursor\\CachedData",
            "Cursor cached data",
            Apps,
            Safe,
            APP,
        ),
        "Cursor",
    ),
];

impl Known {
    fn path(&self, p: &Places) -> Option<String> {
        if let Some((setting, rel)) = self.moved {
            if let Some(base) = p.settings.get(setting) {
                let full = if rel.is_empty() {
                    base.clone()
                } else {
                    format!("{base}\\{rel}")
                };
                // A setting pointing at a drive, or at a main folder, is not a cache.
                let sane = full.get(1..3) == Some(":\\")
                    && full[3..].split('\\').filter(|s| !s.is_empty()).count() >= 2
                    && ![&p.home, &p.local, &p.roaming, &p.program_data, &p.windows]
                        .iter()
                        .chain(&p.programs.iter().collect::<Vec<_>>())
                        .any(|main| within(main, &full));
                return sane.then_some(full);
            }
        }
        let base = match self.base {
            Home => &p.home,
            Local => &p.local,
            Roaming => &p.roaming,
            ProgramData => &p.program_data,
        };
        (!base.is_empty()).then(|| format!("{base}\\{}", self.rel))
    }
}

// ---- build folders ----

pub struct Junk {
    names: &'static [&'static str],
    what: &'static str,
    /// What the user has to do afterwards.
    why: &'static str,
    proof: fn(&Around) -> bool,
}

/// What the rules can see: the folder itself and what sits beside it.
struct Around<'a> {
    beside: &'a [Entry],
    inside: &'a [Entry],
    /// In a Git project that does not track the folder.
    git: bool,
}

impl Around<'_> {
    fn has(&self, names: &[&str]) -> bool {
        self.beside
            .iter()
            .any(|e| !e.is_dir && names.iter().any(|n| e.name.eq_ignore_ascii_case(n)))
    }
    fn has_type(&self, ends: &[&str]) -> bool {
        self.beside
            .iter()
            .any(|e| !e.is_dir && ends.iter().any(|x| e.name.to_lowercase().ends_with(x)))
    }
    fn has_folder(&self, name: &str) -> bool {
        self.beside
            .iter()
            .any(|e| e.is_dir && e.name.eq_ignore_ascii_case(name))
    }
    fn holds(&self, names: &[&str]) -> bool {
        self.inside
            .iter()
            .any(|e| !e.is_dir && names.iter().any(|n| e.name.eq_ignore_ascii_case(n)))
    }
    /// Installed apps ship `package.json` too, but not a lock file or Git.
    fn node_project(&self) -> bool {
        const LOCKS: &[&str] = &[
            "package-lock.json",
            "yarn.lock",
            "pnpm-lock.yaml",
            "bun.lock",
            "bun.lockb",
            "npm-shrinkwrap.json",
        ];
        self.has(&["package.json"]) && (self.git || self.has(LOCKS))
    }
}

pub const JUNK: &[Junk] = &[
    Junk {
        names: &["node_modules"],
        what: "JavaScript packages",
        why: "The project won't run until you install its packages again, such as with 'npm install'.",
        proof: |a| a.node_project(),
    },
    Junk {
        names: &[
            ".next",
            ".nuxt",
            ".svelte-kit",
            ".turbo",
            ".parcel-cache",
            ".angular",
        ],
        what: "Web build output",
        why: "The next build makes it again.",
        proof: |a| a.node_project(),
    },
    Junk {
        names: &["target"],
        what: "Rust build output",
        why: "The next 'cargo build' makes it again.",
        proof: |a| a.has(&["Cargo.toml"]) && a.holds(&["CACHEDIR.TAG", ".rustc_info.json"]),
    },
    Junk {
        names: &[".venv", "venv", "env"],
        what: "Python packages",
        why:
            "The project won't run until you set up Python for it and 'pip install' its packages again.",
        proof: |a| {
            a.holds(&["pyvenv.cfg"])
                && a.has(&["requirements.txt", "pyproject.toml", "Pipfile", "setup.py"])
        },
    },
    Junk {
        names: &["build", "out", "cmake-build-debug", "cmake-build-release"],
        what: "CMake build output",
        why: "You'd have to configure and build the project again.",
        proof: |a| a.has(&["CMakeLists.txt"]) && a.holds(&["CMakeCache.txt"]),
    },
    Junk {
        names: &["build", ".gradle"],
        what: "Gradle build output",
        why: "The next build makes it again.",
        proof: |a| a.git && a.has(&["build.gradle", "build.gradle.kts"]),
    },
    Junk {
        names: &["obj"],
        what: ".NET build files",
        why: "The next build makes them again.",
        proof: |a| a.has_type(&[".csproj", ".fsproj", ".vbproj"]),
    },
    Junk {
        names: &["Library"],
        what: "Unity import cache",
        why: "Unity makes it again when you open the project. That can take an hour or more.",
        proof: |a| a.has_folder("Assets") && a.has_folder("ProjectSettings"),
    },
    Junk {
        names: &["Intermediate", "DerivedDataCache"],
        what: "Unreal build cache",
        why: "Unreal makes it again when you open the project. That can take an hour or more.",
        proof: |a| a.has_type(&[".uproject"]),
    },
];

/// Places where a build-folder name proves nothing, because installed apps,
/// games and extensions use the same names.
fn is_installed(path: &str, p: &Places) -> bool {
    const SHARED: &[&str] = &[
        "appdata",
        "steamapps",
        "steamlibrary",
        "epic games",
        "xboxgames",
        "windowsapps",
        "resources",
        "node_modules",
        "site-packages",
        "program files",
        "program files (x86)",
        "programdata",
        "windows",
    ];
    let inner = path[3.min(path.len())..].to_lowercase();
    let mut above: Vec<&str> = inner.split('\\').collect();
    above.pop();
    above
        .iter()
        .any(|s| s.starts_with(['.', '$']) || SHARED.contains(s))
        || [&p.local, &p.roaming, &p.program_data, &p.windows]
            .iter()
            .any(|b| within(path, b))
        || p.programs.iter().any(|b| within(path, b))
}

/// Looks for the Git project around a folder. `None` means there isn't one;
/// otherwise whether Git keeps anything inside the folder.
fn git_tracks(folder: &str) -> Option<bool> {
    let folder = Path::new(folder);
    let repo = folder
        .ancestors()
        .skip(1)
        .find(|a| a.join(".git").exists())?;
    let mut git = repo.join(".git");
    if git.is_file() {
        // Worktrees and submodules keep a note of where the real folder is.
        let note = std::fs::read_to_string(&git).ok()?;
        git = repo.join(note.strip_prefix("gitdir:")?.trim());
    }
    let rel = folder
        .strip_prefix(repo)
        .ok()?
        .to_str()?
        .replace('\\', "/")
        .to_lowercase();
    let Ok(index) = std::fs::read(git.join("index")) else {
        return Some(git.join("index").exists());
    };
    // Format 4 shortens names, so it can't be searched this way. Assume tracked.
    if index.len() < 12 || &index[..4] != b"DIRC" || index[7] > 3 {
        return Some(true);
    }
    let want = format!("{rel}/").into_bytes();
    Some(
        index
            .to_ascii_lowercase()
            .windows(want.len())
            .any(|w| w == want),
    )
}

/// Applies one build-folder rule to what is on disk right now.
fn junk_proven(rule: &Junk, path: &str, places: &Places) -> bool {
    if is_installed(path, places) {
        return false;
    }
    let Some((parent, name)) = split(path) else {
        return false;
    };
    if !rule.names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
        return false;
    }
    let (Ok(beside), Ok(inside)) = (list(parent), list(path)) else {
        return false;
    };
    let real = beside
        .iter()
        .any(|e| e.is_dir && !e.is_link && e.name.eq_ignore_ascii_case(name));
    let tracked = git_tracks(path);
    real && tracked != Some(true)
        && (rule.proof)(&Around {
            beside: &beside,
            inside: &inside,
            git: tracked.is_some(),
        })
}

// ---- suggestions ----

/// Suggestions for one scanned drive, biggest first. `root` is its letter now.
pub fn find(tree: &Tree, root: &str, places: &Places) -> Vec<Candidate> {
    let mut out = Vec::new();
    let look = |path: &str| lookup(tree, root, path);

    if let Some(id) = look(&places.temp) {
        let old = old_temp(&places.temp);
        let (bytes, files) = old
            .free
            .iter()
            .map(|t| size_of(tree, id, t))
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        for path in old.locked {
            let (bytes, files) = size_of(tree, id, &path);
            out.push(Candidate {
                title: split(&path).map_or("", |p| p.1).into(),
                path,
                group: Group::Temp,
                safety: Safe,
                why: "Only an administrator can remove this. File Explorer can ask for permission."
                    .into(),
                close: "",
                bytes,
                files,
                admin: true,
                idle_days: None,
                file_id: 0,
                rule: Rule::Temp,
            });
        }
        out.push(Candidate {
            path: places.temp.clone(),
            title: "Temporary files".into(),
            group: Group::Temp,
            safety: Safe,
            why: format!(
                "Left behind by apps. Only what nothing has touched for {TEMP_DAYS} days."
            ),
            close: "",
            bytes,
            files,
            admin: false,
            idle_days: None,
            file_id: tree.dirs[id as usize].file_id,
            rule: Rule::Temp,
        });
    }

    for (n, k) in KNOWN.iter().enumerate() {
        let Some(path) = k.path(places) else { continue };
        if let Some(id) = look(&path).filter(|&id| !remembers(tree, id)) {
            let mut c = Candidate {
                title: k.title.into(),
                group: k.group,
                safety: k.safety,
                why: k.why.into(),
                close: k.close,
                ..base(tree, id, path, Rule::Known(n))
            };
            if k.loose {
                // Never promise what an app holds on to.
                for held in loose_items(&c.path).1 {
                    let (bytes, files) = size_of(tree, id, &held);
                    c.bytes = c.bytes.saturating_sub(bytes);
                    c.files = c.files.saturating_sub(files);
                }
            }
            out.push(c);
        }
    }
    for (path, browser) in browser_caches(tree, root, places) {
        if let Some(id) = look(&path).filter(|&id| !remembers(tree, id)) {
            let steam = browser == "Steam";
            out.push(Candidate {
                title: format!("{browser} cache"),
                group: if steam { Apps } else { Group::Web },
                why: if steam {
                    APP
                } else {
                    "Copies of websites. You stay signed in."
                }
                .into(),
                close: browser,
                ..base(tree, id, path, Rule::Browser)
            });
        }
    }

    let now = win::now();
    let mut stack = vec![0 as DirId];
    while let Some(at) = stack.pop() {
        let d = &tree.dirs[at as usize];
        if d.flags & LINK != 0 || d.total_bytes < 20 * MB {
            continue;
        }
        if at != 0 {
            let name = tree.name_text(d.name);
            let parent = tree.name_text(tree.dirs[d.parent as usize].name);
            if name.eq_ignore_ascii_case("shadercache") && parent.eq_ignore_ascii_case("steamapps")
            {
                let path = path_now(tree, at, root);
                out.push(Candidate {
                    title: "Steam shader cache".into(),
                    group: Games,
                    why: SHADERS.into(),
                    close: "Steam",
                    ..base(tree, at, path, Rule::Steam)
                });
                continue;
            }
            let rules = JUNK
                .iter()
                .enumerate()
                .filter(|(_, j)| j.names.iter().any(|n| n.eq_ignore_ascii_case(&name)));
            let mut path = String::new();
            let mut hit = None;
            for (n, j) in rules {
                if path.is_empty() {
                    path = path_now(tree, at, root);
                }
                if !holds_git(tree, at) && junk_proven(j, &path, places) {
                    hit = Some((n, j));
                    break;
                }
            }
            if let Some((n, j)) = hit {
                let idle = idle_days(tree, at, &path, now);
                out.push(Candidate {
                    title: format!("{parent}: {}", j.what),
                    group: Group::Project,
                    safety: Rebuild,
                    why: j.why.into(),
                    idle_days: idle,
                    ..base(tree, at, path, Rule::Junk(n))
                });
                continue;
            }
        }
        stack.extend_from_slice(tree.child_dirs(at));
    }
    out.retain(|c| c.bytes >= 5 * MB);
    out.sort_by_key(|c| std::cmp::Reverse(c.bytes));
    out
}

fn base(tree: &Tree, id: DirId, path: String, rule: Rule) -> Candidate {
    let d = &tree.dirs[id as usize];
    Candidate {
        path,
        title: String::new(),
        group: Apps,
        safety: Safe,
        why: String::new(),
        close: "",
        bytes: d.total_bytes,
        files: d.total_files,
        admin: false,
        idle_days: None,
        file_id: d.file_id,
        rule,
    }
}

/// Folders where apps built on a browser keep sign-ins and page data. An app
/// may start keeping them in what used to be a plain cache.
const REMEMBERS: &[&str] = &[
    "Local Storage",
    "Session Storage",
    "IndexedDB",
    "WebStorage",
];
/// And files, which a scan only lists by name when they are big.
const SIGN_INS: &[&str] = &[
    "Cookies",
    "Login Data",
    "Web Data",
    "cookies.sqlite",
    "logins.json",
    "key4.db",
];

fn remembers(tree: &Tree, id: DirId) -> bool {
    tree.below(id).any(|d| {
        let name = tree.name_text(tree.dirs[d as usize].name);
        REMEMBERS.iter().any(|r| r.eq_ignore_ascii_case(&name))
    })
}

/// The same on the live disk, near the top, where apps keep such things.
fn remembers_now(path: &str, deeper: u32) -> bool {
    // What can't be looked into can't be vouched for.
    let Ok(all) = list(path) else { return true };
    all.iter().any(|e| {
        let names = if e.is_dir { REMEMBERS } else { SIGN_INS };
        names.iter().any(|n| n.eq_ignore_ascii_case(&e.name))
    }) || (deeper > 0
        // Caches with more folders than this side by side are only numbers.
        && all.iter().filter(|e| e.is_dir && !e.is_link).take(40).any(|e| {
            remembers_now(&join(path, &e.name), deeper - 1)
        }))
}

/// Someone may have cloned a project into a folder called `build`.
fn holds_git(tree: &Tree, id: DirId) -> bool {
    tree.below(id)
        .any(|d| tree.name_text(tree.dirs[d as usize].name) == ".git")
}

/// Days since anything in the project changed, leaving out build folders.
fn idle_days(tree: &Tree, junk: DirId, path: &str, now: i64) -> Option<i64> {
    let (parent, _) = split(path)?;
    let files = list(parent)
        .ok()?
        .into_iter()
        .filter(|e| !e.is_dir)
        .map(|e| e.modified);
    let folders = tree
        .child_dirs(tree.dirs[junk as usize].parent)
        .iter()
        .filter_map(|&c| {
            let d = &tree.dirs[c as usize];
            let name = tree.name_text(d.name);
            let is_junk = JUNK
                .iter()
                .any(|j| j.names.iter().any(|n| n.eq_ignore_ascii_case(&name)));
            (c != junk && !is_junk).then_some(d.newest)
        });
    let newest = files.chain(folders).max().filter(|&t| t > 0)?;
    Some(((now - newest) / DAY).max(0))
}

/// The only parts of a browser's folder that are nothing but copies.
const PURE: &[&str] = &["Cache", "Code Cache", "GPUCache", "cache2"];

fn browser_caches(tree: &Tree, root: &str, p: &Places) -> Vec<(String, &'static str)> {
    const BROWSERS: &[(&str, &str)] = &[
        ("Google\\Chrome\\User Data", "Chrome"),
        ("Microsoft\\Edge\\User Data", "Edge"),
        ("BraveSoftware\\Brave-Browser\\User Data", "Brave"),
        ("Mozilla\\Firefox\\Profiles", "Firefox"),
    ];
    let mut out = Vec::new();
    for (rel, browser) in BROWSERS {
        let base = format!("{}\\{rel}", p.local);
        let Some(id) = lookup(tree, root, &base) else {
            continue;
        };
        for &c in tree.child_dirs(id) {
            let profile = tree.name_text(tree.dirs[c as usize].name);
            for cache in PURE {
                out.push((format!("{base}\\{profile}\\{cache}"), *browser));
            }
        }
    }
    // Steam shows its shop with a browser of its own. Beside these, that
    // folder holds sign-ins, so never the whole of it.
    for at in ["", "\\Default"] {
        for cache in PURE {
            let path = format!("{}\\Steam\\htmlcache{at}\\{cache}", p.local);
            out.push((path, "Steam"));
        }
    }
    out
}

// ---- just before removal ----

/// Checks a suggestion against the disk as it is now and returns exactly what
/// to move. Any doubt is an error, and nothing is moved.
pub fn targets(c: &Candidate, places: &Places, stable_ids: bool) -> Result<Vec<String>, String> {
    let gone = || "It is already gone.".to_string();
    if c.admin {
        return Err("Only an administrator can remove it.".into());
    }
    let (parent, name) = split(&c.path).ok_or("That is a whole drive.")?;
    straight(&c.path)?;
    let entry = list(parent)
        .ok()
        .and_then(|l| l.into_iter().find(|e| e.name.eq_ignore_ascii_case(name)))
        .ok_or_else(gone)?;
    if !entry.is_dir || (stable_ids && entry.file_id != c.file_id) {
        return Err("It was replaced since the last scan. Scan again.".into());
    }
    let same = |p: Option<String>| p.is_some_and(|p| p.eq_ignore_ascii_case(&c.path));
    if is_open(c.close) {
        return Err(format!("{} is open. Close it, then try again.", c.close));
    }
    let proven = match &c.rule {
        Rule::Temp => {
            return if same(Some(places.temp.clone())) {
                Ok(old_temp(&places.temp).free)
            } else {
                Err("It is no longer the temporary folder.".into())
            };
        }
        Rule::Known(n) => KNOWN.get(*n).is_some_and(|k| same(k.path(places))),
        Rule::Browser => within(&c.path, &places.local) && PURE.contains(&name),
        Rule::Steam => {
            name.eq_ignore_ascii_case("shadercache")
                && split(parent).is_some_and(|(_, n)| n.eq_ignore_ascii_case("steamapps"))
        }
        Rule::Junk(n) => JUNK
            .get(*n)
            .is_some_and(|j| junk_proven(j, &c.path, places)),
    };
    let cache = matches!(c.rule, Rule::Known(_) | Rule::Browser);
    if !proven || (cache && remembers_now(&c.path, 2)) {
        return Err("It no longer looks safe to remove, so it was left alone.".into());
    }
    if matches!(c.rule, Rule::Known(n) if KNOWN[n].loose) {
        let (free, held) = loose_items(&c.path);
        return if free.is_empty() && !held.is_empty() {
            Err("Something is using it. Close your games and try again.".into())
        } else {
            Ok(free)
        };
    }
    Ok(vec![c.path.clone()])
}

/// What can leave a cache whose files do not need each other, and what has to
/// stay because something holds on to it. Files that share a name, such as
/// `x.bin` and `x.toc`, stay or go together.
fn loose_items(path: &str) -> (Vec<String>, Vec<String>) {
    let set = |name: &str| name.split('.').next().unwrap_or(name).to_lowercase();
    let all: Vec<_> = list(path)
        .unwrap_or_default()
        .into_iter()
        .map(|e| {
            let at = join(path, &e.name);
            let stays = e.is_link || held(&win::wide(&at), e.is_dir).is_some();
            (set(&e.name), at, stays)
        })
        .collect();
    let busy: std::collections::HashSet<&str> = all
        .iter()
        .filter(|(_, _, stays)| *stays)
        .map(|(set, ..)| set.as_str())
        .collect();
    let (stay, go): (Vec<_>, Vec<_>) = all
        .iter()
        .partition(|(set, ..)| busy.contains(set.as_str()));
    let paths = |list: Vec<&(String, String, bool)>| list.iter().map(|i| i.1.clone()).collect();
    (paths(go), paths(stay))
}

/// What keeps this, or anything inside it, from being moved.
fn held(path: &[u16], folder: bool) -> Option<win::OpenError> {
    let mut stack = vec![(path.to_vec(), folder)];
    let mut buf = win::ListBuffer::default();
    while let Some((at, folder)) = stack.pop() {
        let free = win::may_delete(&at).and_then(|()| {
            if !folder {
                return Ok(());
            }
            win::list(&win::open_dir(&at)?, &mut buf, |e| {
                stack.push((win::join(&at, e.name), e.is_dir() && !e.is_link()));
            })
        });
        match free {
            Ok(()) | Err(win::OpenError::Gone) => {}
            Err(e) => return Some(e),
        }
    }
    None
}

/// Makes sure there is no link anywhere on the way, which would mean that we
/// are about to touch another place.
pub(crate) fn straight(path: &str) -> Result<(), String> {
    let mut at = String::new();
    for part in path.split('\\') {
        at = if at.is_empty() {
            format!("{part}\\")
        } else {
            join(&at, part)
        };
        match win::is_link(&win::wide(&at)) {
            Some(false) => {}
            Some(true) => return Err("It now points to another place.".into()),
            None => return Err("It is already gone.".into()),
        }
    }
    Ok(())
}

/// Items in the temporary folder that nothing has touched for a while.
#[derive(Default)]
struct OldTemp {
    free: Vec<String>,
    /// Windows lets only an administrator remove these.
    locked: Vec<String>,
}

/// Looks at created, written and changed times of everything inside each item.
/// Whatever an app holds on to is left out.
fn old_temp(temp: &str) -> OldTemp {
    let limit = win::now() - TEMP_DAYS * DAY;
    let mut out = OldTemp::default();
    let Ok(dir) = win::open_dir(&win::wide(temp)) else {
        return out;
    };
    let _ = win::list(&dir, &mut win::ListBuffer::default(), |e| {
        if e.touched < limit && !e.is_link() {
            let path = join(temp, &String::from_utf16_lossy(e.name));
            let at = win::wide(&path);
            if !e.is_dir() || quiet_since(&at, limit) {
                match held(&at, e.is_dir()) {
                    None => out.free.push(path),
                    Some(win::OpenError::Denied) => out.locked.push(path),
                    Some(_) => {}
                }
            }
        }
    });
    out
}

/// Whether everything below a folder is older than `limit`. Anything that
/// can't be read counts as recent.
fn quiet_since(path: &[u16], limit: i64) -> bool {
    let mut stack = vec![path.to_vec()];
    let mut buf = win::ListBuffer::default();
    while let Some(at) = stack.pop() {
        let Ok(dir) = win::open_dir(&at) else {
            return false;
        };
        let mut quiet = true;
        let done = win::list(&dir, &mut buf, |e| {
            quiet &= e.touched < limit;
            if e.is_dir() && !e.is_link() {
                stack.push(win::join(&at, e.name));
            }
        });
        if done.is_err() || !quiet {
            return false;
        }
    }
    true
}

/// Whether an app named in [`Candidate::close`] is running, also out of sight.
pub fn is_open(app: &str) -> bool {
    let programs: &[&str] = match app {
        "Chrome" => &["chrome.exe"],
        "Edge" => &["msedge.exe"],
        "Brave" => &["brave.exe"],
        "Firefox" => &["firefox.exe"],
        "Steam" => &["steam.exe"],
        "Discord" => &["discord.exe"],
        "Slack" => &["slack.exe"],
        "VS Code" => &["code.exe"],
        "Cursor" => &["cursor.exe"],
        "Adobe apps" => &[
            "adobe premiere pro.exe",
            "adobe media encoder.exe",
            "adobe audition.exe",
            "afterfx.exe",
        ],
        _ => &[],
    };
    !programs.is_empty()
        && win::running()
            .iter()
            .any(|r| programs.contains(&r.as_str()))
}

// ---- paths ----

fn list(path: &str) -> Result<Vec<Entry>, win::OpenError> {
    list_folder(&win::wide(path))
}

/// Parent and name. A drive's top folder keeps its slash.
pub fn split(path: &str) -> Option<(&str, &str)> {
    let at = path.rfind('\\')?;
    let name = &path[at + 1..];
    (!name.is_empty()).then(|| (if at == 2 { &path[..3] } else { &path[..at] }, name))
}

pub(crate) fn join(base: &str, name: &str) -> String {
    format!("{}\\{name}", base.trim_end_matches('\\'))
}

/// Finds a full path in a scan of the drive that now has the letter `root`.
pub fn lookup(tree: &Tree, root: &str, path: &str) -> Option<DirId> {
    let drive = path.get(..2)?;
    if !root.get(..2)?.eq_ignore_ascii_case(drive) {
        return None;
    }
    let parts: Vec<&str> = path[2..].split('\\').filter(|p| !p.is_empty()).collect();
    tree.find(&parts)
        .filter(|&id| tree.dirs[id as usize].flags & LINK == 0)
}

/// Full path of a folder, using the letter the drive has now.
pub fn path_now(tree: &Tree, id: DirId, root: &str) -> String {
    let old = tree.path_text(id);
    format!("{}{}", &root[..1], &old[1..])
}

/// Size of one item inside the temporary folder.
pub fn size_of(tree: &Tree, temp: DirId, path: &str) -> (u64, u64) {
    let Some((_, name)) = split(path) else {
        return (0, 0);
    };
    if let Some(id) = tree
        .child_dirs(temp)
        .iter()
        .find(|&&c| tree.name_text(tree.dirs[c as usize].name) == name)
    {
        let d = &tree.dirs[*id as usize];
        return (d.total_bytes, d.total_files);
    }
    (win::exact_size(&win::wide(path)).unwrap_or(0), 1)
}
