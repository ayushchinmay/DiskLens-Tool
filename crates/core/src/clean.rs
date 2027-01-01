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
use std::collections::{HashMap, HashSet};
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
    /// Only shown, because Windows lets nobody but an administrator touch it.
    ByHand,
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
    /// Tells this cache from other folders. Asked when a setting says where it
    /// is, because people also point those at folders with more in them.
    looks_right: fn(&str) -> bool,
}

/// Settings looked up for [`Known::moved`].
pub const SETTINGS: &[&str] = &[
    "TORCH_HOME",
    "PIP_CACHE_DIR",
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
        looks_right: |_| true,
    }
}
const fn loose(mut k: Known) -> Known {
    k.loose = true;
    k
}
const fn moved(
    mut k: Known,
    setting: &'static str,
    rel: &'static str,
    looks_right: fn(&str) -> bool,
) -> Known {
    k.moved = Some((setting, rel));
    k.looks_right = looks_right;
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
        |p| has_any(p, &["content-v2"]),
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
        is_pip_cache,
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
        is_nuget_store,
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
        |p| has_any(p, &["cache", "index", "src"]),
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
        |p| has_any(p, &["modules-2", "journal-1", "jars-9"]),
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
        |p| has_any(p, &["checkpoints", "trusted_list"]),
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
        if let Some((base, rel)) = self.setting(p) {
            let full = plain(&format!("{base}\\{rel}"))?;
            // A setting pointing at a drive, or at a main folder, is not a cache.
            let main = [
                &p.home,
                &p.local,
                &p.roaming,
                &p.program_data,
                &p.windows,
                &p.documents,
                &p.saved_games,
            ];
            let sane = full[3..].contains('\\')
                && !main.iter().any(|m| within(m, &full))
                && !p.programs.iter().any(|m| within(m, &full));
            return sane.then_some(full);
        }
        let base = match self.base {
            Home => &p.home,
            Local => &p.local,
            Roaming => &p.roaming,
            ProgramData => &p.program_data,
        };
        (!base.is_empty()).then(|| format!("{base}\\{}", self.rel))
    }

    /// The setting that says where it is, if the user has one.
    fn setting<'a>(&self, p: &'a Places) -> Option<(&'a String, &'static str)> {
        let (setting, rel) = self.moved?;
        Some((p.settings.get(setting)?, rel))
    }

    /// Whether what is there now is this cache, and nothing else with it.
    fn fits(&self, path: &str, p: &Places) -> bool {
        self.setting(p).is_none() || (self.looks_right)(path)
    }
}

/// A full path without doubled slashes. `None` if it has parts that Windows
/// reads as something else.
fn plain(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('\\').filter(|s| !s.is_empty()).collect();
    let drive = parts
        .first()
        .is_some_and(|d| d.len() == 2 && d.ends_with(':') && d.as_bytes()[0].is_ascii_alphabetic());
    let odd = parts.iter().any(|s| s.ends_with(['.', ' ']));
    (drive && parts.len() > 1 && !odd).then(|| parts.join("\\"))
}

fn has_any(path: &str, names: &[&str]) -> bool {
    let named = |e: &Entry| names.iter().any(|n| e.name.eq_ignore_ascii_case(n));
    list(path).is_ok_and(|all| all.iter().any(named))
}

/// Holds nothing but what pip puts there.
fn is_pip_cache(path: &str) -> bool {
    const PIP: &[&str] = &["http", "http-v2", "wheels", "selfcheck", "CACHEDIR.TAG"];
    let of_pip = |e: &Entry| PIP.iter().any(|n| e.name.eq_ignore_ascii_case(n));
    list(path).is_ok_and(|all| all.iter().all(of_pip))
}

/// Every folder is a package: one folder for each version, with NuGet's note.
fn is_nuget_store(path: &str) -> bool {
    let note = |e: &Entry| {
        e.name.eq_ignore_ascii_case(".nupkg.metadata") || e.name.ends_with(".nupkg.sha512")
    };
    let version = |at: &str| list(at).is_ok_and(|all| all.iter().any(note));
    let package = |at: &str| {
        list(at).is_ok_and(|all| {
            let whole = |e: &Entry| e.is_dir && !e.is_link && version(&join(at, &e.name));
            all.iter().all(whole)
        })
    };
    list(path).is_ok_and(|all| {
        all.iter().all(|e| {
            e.is_dir && !e.is_link && (e.name == ".tools" || package(&join(path, &e.name)))
        })
    })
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
            .any(|e| names.iter().any(|n| e.name.eq_ignore_ascii_case(n)))
    }
    /// Nothing else is directly inside, such as scripts of the user's own.
    fn holds_only(&self, names: &[&str]) -> bool {
        self.inside
            .iter()
            .all(|e| names.iter().any(|n| e.name.eq_ignore_ascii_case(n)))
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
            const USUAL: &[&str] = &[
                "pyvenv.cfg",
                "Lib",
                "lib64",
                "Scripts",
                "bin",
                "Include",
                "share",
                "etc",
                "man",
                ".gitignore",
                ".lock",
                "CACHEDIR.TAG",
            ];
            a.holds(&["pyvenv.cfg"])
                && a.holds_only(USUAL)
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
        proof: |a| {
            const MADE: &[&str] = &[
                "tmp",
                "classes",
                "libs",
                "intermediates",
                "outputs",
                "reports",
                "buildOutputCleanup",
                "vcs-1",
            ];
            a.git && a.has(&["build.gradle", "build.gradle.kts"]) && a.holds(MADE)
        },
    },
    Junk {
        names: &["obj"],
        what: ".NET build files",
        why: "The next build makes them again.",
        proof: |a| {
            a.has_type(&[".csproj", ".fsproj", ".vbproj"])
                && a.holds(&["project.assets.json", "Debug", "Release"])
        },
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
    let rel = folder.strip_prefix(repo).ok()?.to_str()?;
    let want = format!("{}/", rel.replace('\\', "/").to_ascii_lowercase()).into_bytes();
    let Ok(index) = std::fs::read(git.join("index")) else {
        return Some(git.join("index").exists());
    };
    // Git can keep part of its list in a second file. Assume tracked then.
    let split = std::fs::read_dir(&git).is_ok_and(|all| {
        all.flatten()
            .any(|f| f.file_name().to_string_lossy().starts_with("sharedindex."))
    });
    // Format 4 shortens names, so it can't be searched this way. Assume tracked.
    if split || index.len() < 12 || &index[..4] != b"DIRC" || index[7] > 3 {
        return Some(true);
    }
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
        let inside = Inside::of(tree, id);
        let sizes = old.free.iter().map(|t| inside.size(t));
        let (bytes, files) = sizes.fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        for path in old.locked {
            // Where it can't be looked into, the scan may still know its dates.
            if inside.newest(&path) >= old.limit {
                continue;
            }
            let (bytes, files) = inside.size(&path);
            out.push(Candidate {
                title: split(&path).map_or("", |p| p.1).into(),
                group: Group::Temp,
                why: "Left behind by an app.".into(),
                bytes,
                files,
                admin: true,
                file_id: 0,
                ..base(tree, id, path, Rule::ByHand)
            });
        }
        out.push(Candidate {
            title: "Temporary files".into(),
            group: Group::Temp,
            why: format!(
                "Left behind by apps. Only what nothing has touched for {TEMP_DAYS} days."
            ),
            bytes,
            files,
            ..base(tree, id, places.temp.clone(), Rule::Temp)
        });
    }
    crash_reports(tree, root, places, &mut out);

    for (n, k) in KNOWN.iter().enumerate() {
        let Some(path) = k.path(places) else { continue };
        let Some(id) = look(&path) else { continue };
        if remembers(tree, id) || !k.fits(&path, places) {
            continue;
        }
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
            let inside = Inside::of(tree, id);
            for held in loose_items(&c.path).1 {
                let (bytes, files) = inside.size(&held);
                c.bytes = c.bytes.saturating_sub(bytes);
                c.files = c.files.saturating_sub(files);
            }
        }
        // Shared by everyone on this PC, so Windows may want an administrator.
        if matches!(k.base, ProgramData)
            && held(&win::wide(&c.path), true) == Some(win::OpenError::Denied)
        {
            (c.admin, c.rule) = (true, Rule::ByHand);
        }
        out.push(c);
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
    only_what_comes_free(tree, root, &mut out);
    out.retain(|c| c.bytes >= 5 * MB);
    out.sort_by_key(|c| std::cmp::Reverse(c.bytes));
    out
}

/// What Windows wrote down when a part of it stopped working. These can be as
/// big as the PC's memory, and nothing ever clears some of them.
fn crash_reports(tree: &Tree, root: &str, places: &Places, out: &mut Vec<Candidate>) {
    let limit = win::now() - TEMP_DAYS * DAY;
    let Some(windows) = lookup(tree, root, &places.windows) else {
        return;
    };
    let mut add = |id: DirId, path: String, only: &dyn Fn(&str) -> bool| {
        let (mut bytes, mut files) = (0, 0);
        for f in tree
            .child_files(id)
            .iter()
            .map(|&f| &tree.files[f as usize])
        {
            if f.modified < limit && only(&tree.name_text(f.name).to_lowercase()) {
                (bytes, files) = (bytes + f.bytes, files + 1);
            }
        }
        if files > 0 {
            out.push(Candidate {
                title: "Windows crash reports".into(),
                why: "Written when part of Windows, such as the graphics driver, stopped working. Only useful to whoever is fixing that.".into(),
                bytes,
                files,
                admin: true,
                ..base(tree, id, path, Rule::ByHand)
            });
        }
    };
    add(windows, join(&places.windows, "MEMORY.DMP"), &|n| {
        n == "memory.dmp"
    });
    let live = join(&places.windows, "LiveKernelReports");
    for id in lookup(tree, root, &live)
        .into_iter()
        .flat_map(|id| tree.below(id))
    {
        add(id, path_now(tree, id, root), &|n| n.ends_with(".dmp"));
    }
}

/// Takes out what would not come free, because the same file also has a name
/// outside the folder. Some tools link one copy into many projects.
fn only_what_comes_free(tree: &Tree, root: &str, all: &mut [Candidate]) {
    let mut of: HashMap<DirId, usize> = HashMap::new();
    for (n, c) in all.iter().enumerate() {
        let whole = !matches!(c.rule, Rule::Temp | Rule::ByHand);
        if let Some(id) = lookup(tree, root, &c.path).filter(|_| whole) {
            of.extend(tree.below(id).map(|d| (d, n)));
        }
    }
    for (owner, bytes, dirs) in tree.links() {
        if let Some(&n) = of.get(&owner()) {
            if dirs.iter().any(|d| of.get(&d.1) != Some(&n)) {
                all[n].bytes = all[n].bytes.saturating_sub(bytes);
                all[n].files = all[n].files.saturating_sub(1);
            }
        }
    }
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

/// Someone may have cloned a project into a folder called `build`. What was
/// put there after the scan is found by [`reason_to_stay`].
fn holds_git(tree: &Tree, id: DirId) -> bool {
    tree.below(id).any(|d| {
        tree.name_text(tree.dirs[d as usize].name)
            .eq_ignore_ascii_case(".git")
    })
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
        Rule::Known(n) => KNOWN
            .get(*n)
            .is_some_and(|k| same(k.path(places)) && k.fits(&c.path, places)),
        Rule::Browser => within(&c.path, &places.local) && PURE.contains(&name),
        Rule::Steam => {
            name.eq_ignore_ascii_case("shadercache")
                && split(parent).is_some_and(|(_, n)| n.eq_ignore_ascii_case("steamapps"))
        }
        Rule::Junk(n) => JUNK
            .get(*n)
            .is_some_and(|j| junk_proven(j, &c.path, places)),
        Rule::ByHand => false,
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
    match reason_to_stay(&c.path, matches!(c.rule, Rule::Junk(_))) {
        Some(why) => Err(why.into()),
        None => Ok(vec![c.path.clone()]),
    }
}

/// Goes through a folder as it is now, for what a saved scan can't tell: a
/// program that is running from it, or a project that was cloned into it.
pub(crate) fn reason_to_stay(path: &str, project: bool) -> Option<&'static str> {
    let mut stack = vec![win::wide(path)];
    let mut buf = win::ListBuffer::default();
    while let Some(at) = stack.pop() {
        let mut why = None;
        let looked = win::open_dir(&at).and_then(|dir| {
            win::list(&dir, &mut buf, |e| {
                if project && is_git(e.name) {
                    why = Some("There is a Git project inside, so it was left alone.");
                } else if e.is_link() {
                } else if e.is_dir() {
                    stack.push(win::join(&at, e.name));
                } else if is_program(e.name) && win::is_running(&win::join(&at, e.name)) {
                    why = Some("A program is running from it. Close that and try again.");
                }
            })
        });
        match looked {
            _ if why.is_some() => return why,
            Ok(()) | Err(win::OpenError::Gone) => {}
            Err(_) => return Some("Windows would not show all of it, so it was left alone."),
        }
    }
    None
}

fn is_git(name: &[u16]) -> bool {
    name.len() == 4 && String::from_utf16_lossy(name).eq_ignore_ascii_case(".git")
}

/// Whether Windows could be running code from a file with this name.
fn is_program(name: &[u16]) -> bool {
    let end = String::from_utf16_lossy(&name[name.len().saturating_sub(5)..]).to_lowercase();
    [".exe", ".dll", ".pyd", ".node", ".ocx", ".sys"]
        .iter()
        .any(|x| end.ends_with(x))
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
    let busy: HashSet<&str> = all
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
                return if is_program(&at) && win::is_running(&at) {
                    Err(win::OpenError::IN_USE)
                } else {
                    Ok(())
                };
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
    /// Windows lets only an administrator remove these, or look into them.
    locked: Vec<String>,
    /// What was touched after this is not old.
    limit: i64,
}

/// Looks at created, written and changed times of everything inside each item.
/// Whatever an app holds on to is left out.
fn old_temp(temp: &str) -> OldTemp {
    let limit = win::now() - TEMP_DAYS * DAY;
    let mut out = OldTemp {
        limit,
        ..OldTemp::default()
    };
    let Ok(dir) = win::open_dir(&win::wide(temp)) else {
        return out;
    };
    let _ = win::list(&dir, &mut win::ListBuffer::default(), |e| {
        if e.touched < limit && !e.is_link() {
            let path = join(temp, &String::from_utf16_lossy(e.name));
            let at = win::wide(&path);
            let quiet = if e.is_dir() {
                quiet_since(&at, limit)
            } else {
                Ok(true)
            };
            match quiet.map(|q| q.then(|| held(&at, e.is_dir()))) {
                Ok(Some(None)) => out.free.push(path),
                Ok(Some(Some(win::OpenError::Denied))) | Err(win::OpenError::Denied) => {
                    out.locked.push(path)
                }
                _ => {}
            }
        }
    });
    out
}

/// Whether everything below a folder is older than `limit`. An error if part
/// of it can't be read and the rest is old.
fn quiet_since(path: &[u16], limit: i64) -> Result<bool, win::OpenError> {
    let mut stack = vec![path.to_vec()];
    let mut buf = win::ListBuffer::default();
    let mut unread = None;
    while let Some(at) = stack.pop() {
        let mut quiet = true;
        let done = win::open_dir(&at).and_then(|dir| {
            win::list(&dir, &mut buf, |e| {
                quiet &= e.touched < limit;
                if e.is_dir() && !e.is_link() {
                    stack.push(win::join(&at, e.name));
                }
            })
        });
        if !quiet {
            return Ok(false);
        }
        unread = unread.or(done.err());
    }
    unread.map_or(Ok(true), Err)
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

/// Sizes of what is directly inside one folder. Keeps the names at hand,
/// because a temporary folder can hold thousands of things.
pub struct Inside<'a> {
    tree: &'a Tree,
    dirs: HashMap<String, DirId>,
}

impl<'a> Inside<'a> {
    pub fn of(tree: &'a Tree, folder: DirId) -> Self {
        let named = |&c: &DirId| (tree.name_text(tree.dirs[c as usize].name), c);
        Inside {
            tree,
            dirs: tree.child_dirs(folder).iter().map(named).collect(),
        }
    }

    fn dir(&self, path: &str) -> Option<&crate::tree::Dir> {
        let id = self.dirs.get(split(path)?.1)?;
        Some(&self.tree.dirs[*id as usize])
    }

    /// Bytes and files of one item, by its full path.
    pub fn size(&self, path: &str) -> (u64, u64) {
        match self.dir(path) {
            Some(d) => (d.total_bytes, d.total_files),
            None => (win::exact_size(&win::wide(path)).unwrap_or(0), 1),
        }
    }

    /// The last change to a file in it that the scan saw.
    fn newest(&self, path: &str) -> i64 {
        self.dir(path).map_or(0, |d| d.newest)
    }
}
