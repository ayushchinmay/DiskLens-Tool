//! What is installed, according to Windows, the Microsoft Store, Steam and
//! Epic. Everything here only reads.

use crate::win::wide;
use std::collections::BTreeMap;
use std::path::Path;
use windows_sys::core::GUID;
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::UI::Shell::{
    FOLDERID_CommonPrograms, FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Programs,
    FOLDERID_PublicDesktop, FOLDERID_SavedGames, SHGetKnownFolderPath, SHLoadIndirectString,
};

pub const DOCUMENTS: GUID = FOLDERID_Documents;
pub const SAVED_GAMES: GUID = FOLDERID_SavedGames;
/// The Start menu and the desktop, for this user and for everyone.
pub const SHORTCUTS: [GUID; 4] = [
    FOLDERID_Programs,
    FOLDERID_Desktop,
    FOLDERID_CommonPrograms,
    FOLDERID_PublicDesktop,
];
pub const DOWNLOADS: GUID = GUID::from_u128(0x374de290_123f_4565_9164_39c4925e467b);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    #[default]
    Windows,
    Store,
    Steam,
    Epic,
}

/// Where something is noted as installed, to find that note again later.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Listed {
    #[default]
    Nowhere,
    /// Windows' own list: for everyone or for this user, and its name there.
    Windows {
        everyone: bool,
        old: bool,
        name: String,
    },
    /// A package family.
    Store(String),
    /// A file that Steam or Epic keeps about a game.
    Note(String),
}

impl Listed {
    /// Whether it is still installed.
    pub fn is_there(&self) -> bool {
        match self {
            Listed::Nowhere => false,
            Listed::Windows { .. } => self
                .key()
                .is_some_and(|k| !k.text("DisplayName").is_empty()),
            Listed::Store(family) => Key::open(HKEY_CURRENT_USER, PACKAGES, 0).is_some_and(|l| {
                l.children()
                    .iter()
                    .any(|f| family_of(f) == Some(family.clone()))
            }),
            Listed::Note(file) => Path::new(file).exists(),
        }
    }

    fn key(&self) -> Option<Key> {
        let Listed::Windows {
            everyone,
            old,
            name,
        } = self
        else {
            return None;
        };
        let (hive, view) = shelf(*everyone, *old);
        Key::open(hive, &format!("{PROGRAMS}\\{name}"), view)
    }
}

/// For telling the window which one is meant. Only ever compared.
impl std::fmt::Display for Listed {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Listed::Nowhere => Ok(()),
            Listed::Windows {
                everyone,
                old,
                name,
            } => write!(f, "windows {everyone} {old} {name}"),
            Listed::Store(family) => write!(f, "store {family}"),
            Listed::Note(file) => write!(f, "note {file}"),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Installed {
    pub name: String,
    pub maker: String,
    pub source: Source,
    /// Folders that are certainly its own.
    pub folders: Vec<String>,
    /// Other names it goes by, such as its program file.
    pub also: Vec<String>,
    /// Store package family, which is also the name of its data folder.
    pub package: String,
    /// Steam's number for a game, used in folder names.
    pub steam_id: String,
    /// Where its picture can be found, for [`crate::icon`].
    pub icon: String,
    pub listed: Listed,
    /// What Windows' list runs to uninstall it.
    pub remover: String,
    /// Windows Installer put it there, and can take it away.
    pub msi: bool,
    /// Its maker says it has to stay.
    pub stays: bool,
}

/// Everything installed for this user or for everyone.
pub fn installed(program_data: &str) -> Vec<Installed> {
    let mut all = programs();
    all.extend(store_apps());
    all.extend(steam_games());
    all.extend(epic_games(program_data));
    all
}

// ---- programs ----

const PROGRAMS: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall";

/// Where Windows keeps its list: for everyone or for this user, and apart for
/// old 32-bit programs.
fn shelf(everyone: bool, old: bool) -> (HKEY, u32) {
    match (everyone, old) {
        (true, false) => (HKEY_LOCAL_MACHINE, KEY_WOW64_64KEY),
        (true, true) => (HKEY_LOCAL_MACHINE, KEY_WOW64_32KEY),
        (false, _) => (HKEY_CURRENT_USER, 0),
    }
}

fn programs() -> Vec<Installed> {
    let mut out = Vec::new();
    for (everyone, old) in [(true, false), (true, true), (false, false)] {
        let (hive, view) = shelf(everyone, old);
        let Some(list) = Key::open(hive, PROGRAMS, view) else {
            continue;
        };
        out.extend(list.children().into_iter().filter_map(|name| {
            let k = Key::open(list.0, &name, view)?;
            let listed = Listed::Windows {
                everyone,
                old,
                name,
            };
            program(&k, listed)
        }));
    }
    out
}

/// What Windows' list says about one program, or nothing if it is only a part
/// of something else, which is listed on its own.
fn program(k: &Key, listed: Listed) -> Option<Installed> {
    let name = k.text("DisplayName");
    if name.is_empty() || k.number("SystemComponent") == Some(1) {
        return None;
    }
    let icon = program_in(&k.text("DisplayIcon"));
    let remover = k.text("UninstallString");
    let mut folders = vec![k.text("InstallLocation").replace('/', "\\")];
    folders[0] = folders[0].trim_matches(['"', ' ', '\\']).to_string();
    if folders[0].is_empty() {
        folders = [&icon, &program_in(&remover)]
            .iter()
            .filter_map(|p| crate::clean::split(p).map(|s| s.0.to_string()))
            .collect();
    }
    folders.retain(|f| !f.is_empty());
    Some(Installed {
        also: stem(&icon).into_iter().collect(),
        name,
        maker: k.text("Publisher"),
        folders,
        // A library only shows a blank page, so another app's will do.
        icon: if icon.to_lowercase().ends_with(".dll") {
            String::new()
        } else {
            icon
        },
        listed,
        remover,
        msi: k.number("WindowsInstaller") == Some(1),
        stays: k.number("NoRemove") == Some(1),
        ..Default::default()
    })
}

/// The same program as Windows lists it now.
pub fn again(a: &Installed) -> Option<Installed> {
    match a.listed.key() {
        Some(k) => program(&k, a.listed.clone()),
        None => a.listed.is_there().then(|| a.clone()),
    }
}

/// Pulls the program's path out of `"C:\x y\a.exe" /flag` or `C:\x y\a.exe,0`.
fn program_in(text: &str) -> String {
    let t = text.trim().replace('/', "\\");
    let path = match t.strip_prefix('"') {
        Some(rest) => rest.split('"').next().unwrap_or("").to_string(),
        None => {
            let low = t.to_lowercase();
            let end = [".exe", ".ico", ".dll"]
                .iter()
                .filter_map(|e| low.find(e).map(|i| i + 4))
                .min();
            end.and_then(|e| t.get(..e)).unwrap_or("").to_string()
        }
    };
    if path.get(1..3) == Some(":\\") {
        path
    } else {
        String::new()
    }
}

fn stem(path: &str) -> Option<String> {
    let (_, name) = crate::clean::split(path)?;
    name.to_lowercase()
        .strip_suffix(".exe")
        .map(|s| name[..s.len()].to_string())
}

// ---- Store apps ----

const PACKAGES: &str = "Software\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\Repository\\Packages";

/// `Name_Version_Type_Resource_MakerId` belongs to `Name_MakerId`.
fn family_of(full: &str) -> Option<String> {
    let (id, maker) = (full.split_once('_')?.0, full.rsplit_once('_')?.1);
    Some(format!("{id}_{maker}"))
}

fn store_apps() -> Vec<Installed> {
    let Some(list) = Key::open(HKEY_CURRENT_USER, PACKAGES, 0) else {
        return Vec::new();
    };
    let mut by_family: BTreeMap<String, Installed> = BTreeMap::new();
    for full in list.children() {
        let Some(k) = Key::open(list.0, &full, 0) else {
            continue;
        };
        let Some(family) = family_of(&full) else {
            continue;
        };
        let id = family.split('_').next().unwrap_or("");
        let app = by_family
            .entry(family.clone())
            .or_insert_with(|| Installed {
                name: store_name(&k.text("DisplayName"), &full, id),
                source: Source::Store,
                package: family.clone(),
                listed: Listed::Store(family.clone()),
                also: id
                    .rsplit('.')
                    .next()
                    .map(str::to_string)
                    .into_iter()
                    .collect(),
                ..Default::default()
            });
        let folder = k.text("PackageRootFolder");
        if !folder.is_empty() {
            // Language and picture packs have something between the last two lines.
            if app.icon.is_empty() || full.contains("__") {
                app.icon = format!("{folder}\\AppxManifest.xml");
            }
            app.folders.push(folder);
        }
    }
    by_family.into_values().collect()
}

/// Many Store apps name themselves with a reference that Windows has to look up.
fn store_name(given: &str, full: &str, id: &str) -> String {
    let found = if given.starts_with("@{") {
        look_up(given)
    } else if let Some(rest) = given.strip_prefix("ms-resource:") {
        let inner = if rest.starts_with("//") {
            given.to_string()
        } else if rest.contains('/') {
            format!("ms-resource://{id}/{}", rest.trim_start_matches('/'))
        } else {
            format!("ms-resource://{id}/resources/{rest}")
        };
        look_up(&format!("@{{{full}?{inner}}}"))
    } else {
        Some(given.to_string())
    };
    found
        .filter(|n| !n.is_empty() && !n.contains("ms-resource"))
        .unwrap_or_else(|| id.rsplit('.').next().unwrap_or(id).to_string())
}

fn look_up(reference: &str) -> Option<String> {
    let mut from = wide(reference);
    from.push(0);
    let mut out = [0u16; 512];
    let hr = unsafe {
        SHLoadIndirectString(
            from.as_ptr(),
            out.as_mut_ptr(),
            out.len() as u32,
            std::ptr::null(),
        )
    };
    (hr == 0).then(|| until_nul(&out))
}

// ---- games ----

fn steam_games() -> Vec<Installed> {
    let Some(k) = Key::open(HKEY_CURRENT_USER, "Software\\Valve\\Steam", 0) else {
        return Vec::new();
    };
    let steam = k.text("SteamPath").replace('/', "\\");
    if steam.is_empty() {
        return Vec::new();
    }
    let list = format!("{steam}\\steamapps\\libraryfolders.vdf");
    let mut libraries = vec![steam];
    for (key, value) in pairs(&std::fs::read_to_string(list).unwrap_or_default()) {
        if key == "path" && !libraries.iter().any(|l| l.eq_ignore_ascii_case(&value)) {
            libraries.push(value);
        }
    }
    let pictures = format!("{}\\appcache\\librarycache", libraries[0]);
    let mut all: Vec<Installed> = libraries.iter().flat_map(|l| steam_library(l)).collect();
    for g in &mut all {
        // The only loose picture in a game's folder is its icon.
        let files = std::fs::read_dir(format!("{pictures}\\{}", g.steam_id));
        let files = files.into_iter().flatten().flatten().map(|e| e.path());
        g.icon = files
            .filter(|p| {
                let long = p.file_stem().is_some_and(|s| s.len() == 40);
                long && p.extension().is_some_and(|e| e == "jpg")
            })
            .find_map(|p| p.to_str().map(str::to_string))
            .unwrap_or_default();
    }
    all
}

/// Reads the notes Steam keeps about each game in one library folder.
pub fn steam_library(library: &str) -> Vec<Installed> {
    let apps = format!("{library}\\steamapps");
    let notes = std::fs::read_dir(&apps).into_iter().flatten().flatten();
    notes
        .filter(|e| {
            let n = e.file_name().to_string_lossy().to_lowercase();
            n.starts_with("appmanifest_") && n.ends_with(".acf")
        })
        .filter_map(|e| {
            let note: BTreeMap<_, _> = pairs(&std::fs::read_to_string(e.path()).ok()?)
                .into_iter()
                .rev()
                .collect();
            let (id, folder) = (note.get("appid")?.clone(), note.get("installdir")?);
            Some(Installed {
                name: note.get("name")?.clone(),
                source: Source::Steam,
                folders: vec![
                    format!("{apps}\\common\\{folder}"),
                    format!("{apps}\\workshop\\content\\{id}"),
                    format!("{apps}\\shadercache\\{id}"),
                ],
                also: vec![folder.clone()],
                steam_id: id,
                listed: Listed::Note(e.path().to_string_lossy().into_owned()),
                ..Default::default()
            })
        })
        .collect()
}

/// Steam's own format: one `"name" "value"` per line.
fn pairs(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.trim().split('"').skip(1).step_by(2);
            let (k, v) = (parts.next()?, parts.next()?);
            Some((k.to_lowercase(), v.replace("\\\\", "\\")))
        })
        .collect()
}

fn epic_games(program_data: &str) -> Vec<Installed> {
    let notes = Path::new(program_data).join("Epic\\EpicGamesLauncher\\Data\\Manifests");
    let files = std::fs::read_dir(notes).into_iter().flatten().flatten();
    files
        .filter(|e| e.path().extension().is_some_and(|x| x == "item"))
        .filter_map(|e| {
            let text = std::fs::read_to_string(e.path()).ok()?;
            // One setting per line, so the few needed can be read directly.
            let get = |name: &str| {
                let key = format!("\"{name}\": \"");
                let line = text.lines().find_map(|l| l.trim().strip_prefix(&key))?;
                let value = line.trim_end_matches([',', '"', ' ']);
                Some(value.replace("\\\\", "\\").replace('/', "\\"))
            };
            let folder = get("InstallLocation")?;
            Some(Installed {
                name: get("DisplayName")?,
                source: Source::Epic,
                icon: get("LaunchExecutable").map_or(String::new(), |e| format!("{folder}\\{e}")),
                folders: vec![folder],
                listed: Listed::Note(e.path().to_string_lossy().into_owned()),
                ..Default::default()
            })
        })
        .collect()
}

// ---- asking Windows ----

pub fn known_folder(id: &GUID) -> String {
    unsafe {
        let mut raw = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(id, 0, std::ptr::null_mut(), &mut raw);
        let mut text = String::new();
        if hr == 0 && !raw.is_null() {
            let len = (0..).take_while(|&i| *raw.add(i) != 0).count();
            text = String::from_utf16_lossy(std::slice::from_raw_parts(raw, len));
        }
        CoTaskMemFree(raw as _);
        text
    }
}

fn until_nul(text: &[u16]) -> String {
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

/// A number from the user's own settings in the registry.
pub(crate) fn user_number(path: &str, name: &str) -> Option<u32> {
    Key::open(HKEY_CURRENT_USER, path, 0)?.number(name)
}

struct Key(HKEY);

impl Key {
    fn open(parent: HKEY, path: &str, view: u32) -> Option<Key> {
        let mut path = wide(path);
        path.push(0);
        let mut key: HKEY = std::ptr::null_mut();
        let r = unsafe { RegOpenKeyExW(parent, path.as_ptr(), 0, KEY_READ | view, &mut key) };
        (r == ERROR_SUCCESS).then_some(Key(key))
    }

    fn children(&self) -> Vec<String> {
        let mut out = Vec::new();
        loop {
            // 255 is the longest name Windows allows here.
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            let r = unsafe {
                RegEnumKeyExW(
                    self.0,
                    out.len() as u32,
                    name.as_mut_ptr(),
                    &mut len,
                    std::ptr::null(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                )
            };
            if r != ERROR_SUCCESS {
                return out;
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
    }

    fn get(&self, name: &str, kinds: u32) -> Option<Vec<u16>> {
        let mut name = wide(name);
        name.push(0);
        let mut bytes = 0u32;
        let mut ask = |out: *mut u16, bytes: &mut u32| unsafe {
            RegGetValueW(
                self.0,
                std::ptr::null(),
                name.as_mut_ptr(),
                kinds,
                std::ptr::null_mut(),
                out as _,
                bytes,
            )
        };
        if ask(std::ptr::null_mut(), &mut bytes) != ERROR_SUCCESS || bytes == 0 {
            return None;
        }
        let mut out = vec![0u16; (bytes as usize).div_ceil(2) + 1];
        bytes = out.len() as u32 * 2;
        (ask(out.as_mut_ptr(), &mut bytes) == ERROR_SUCCESS).then_some(out)
    }

    fn text(&self, name: &str) -> String {
        self.get(name, RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ)
            .map_or(String::new(), |t| until_nul(&t).trim().to_string())
    }

    fn number(&self, name: &str) -> Option<u32> {
        let v = self.get(name, RRF_RT_REG_DWORD)?;
        Some(v[0] as u32 | (v[1] as u32) << 16)
    }
}

impl Drop for Key {
    fn drop(&mut self) {
        unsafe { RegCloseKey(self.0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_program_in_messy_settings() {
        let p = program_in;
        assert_eq!(p(r#""C:\A b\un.exe" /S"#), r"C:\A b\un.exe");
        assert_eq!(p(r"C:\A b\un.exe,0"), r"C:\A b\un.exe");
        assert_eq!(p(r"C:/A b/app.ico"), r"C:\A b\app.ico");
        assert_eq!(p("MsiExec.exe /X{1-2}"), "");
        assert_eq!(p(""), "");
        assert_eq!(stem(r"C:\A\Cool App.EXE").as_deref(), Some("Cool App"));
        assert_eq!(stem(r"C:\A\x.ico"), None);
    }

    #[test]
    fn a_package_belongs_to_its_family() {
        let f = |full: &str| family_of(full);
        assert_eq!(f("A.B_1.0_x64__9q").as_deref(), Some("A.B_9q"));
        assert_eq!(
            f("A.B_1.0_neutral_split.scale-125_9q").as_deref(),
            Some("A.B_9q")
        );
        assert_eq!(f("odd"), None);
    }

    #[test]
    fn reads_steam_notes() {
        let got = pairs("\"AppState\"\n{\n\t\"appid\"\t\t\"42\"\n\t\"path\"\t\t\"D:\\\\Games\"\n}");
        let want = [("appid", "42"), ("path", r"D:\Games")];
        assert_eq!(got, want.map(|(a, b)| (a.to_string(), b.to_string())));
    }

    #[test]
    fn this_pc_lists_something() {
        let all = installed(&std::env::var("ProgramData").unwrap());
        assert!(!all.is_empty() && all.iter().all(|a| !a.name.is_empty()));
        assert!(all.iter().take(20).all(|a| a.listed.is_there()));
        let first = all.iter().find(|a| a.source == Source::Windows).unwrap();
        assert_eq!(again(first).unwrap().remover, first.remover);
        let mut gone = first.clone();
        gone.listed = Listed::Store("No.Such.App_123".into());
        assert!(again(&gone).is_none());
        assert!(known_folder(&DOCUMENTS).contains(":\\"));
    }
}
