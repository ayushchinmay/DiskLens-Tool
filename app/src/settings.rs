//! What the user chose, kept in a small file beside the saved scans.

use crate::store::Scanned;
use disklens_core::clean::{lookup, split};
use disklens_core::installed::{known_folder, DOWNLOADS};
use disklens_core::places::within;
use disklens_core::Tree;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    /// `light`, `dark`, or anything else to do as Windows does.
    pub theme: String,
    /// `rings`, or blocks.
    pub map: String,
    /// The map is coloured by how long ago things were added or changed.
    pub ages: bool,
    /// `vivid`, or soft.
    pub colours: String,
    /// `more`, or only the big things.
    pub detail: String,
    pub skip_downloads: bool,
    pub skip_windows: bool,
    /// Full scans as administrator, which Windows asks about each time.
    pub fast: bool,
    /// Other folders to leave out.
    pub skip: Vec<String>,
}

const FILE: &str = "settings.json";

impl Settings {
    pub fn load(data: &Path) -> Self {
        load_json(data, FILE)
    }

    pub fn save(&self, data: &Path) -> Result<(), String> {
        save_json(data, FILE, self)
    }

    /// Everything to leave out, on any drive.
    pub fn left_out(&self) -> Vec<String> {
        let mut all = self.skip.clone();
        if self.skip_downloads {
            all.push(known_folder(&DOWNLOADS));
        }
        if self.skip_windows {
            let windows = std::env::var("SystemRoot").unwrap_or_default();
            let drive = windows.get(..2).unwrap_or("C:").to_string();
            let also = [
                "pagefile.sys",
                "swapfile.sys",
                "hiberfil.sys",
                "Recovery",
                "System Volume Information",
                "$WinREAgent",
            ];
            all.extend(also.map(|n| format!("{drive}\\{n}")));
            all.push(windows);
        }
        // A whole drive can't be left out, and neither can nothing at all.
        all.retain(|p| p.trim_end_matches('\\').len() > 3);
        all
    }
}

/// Written beside the old file first, so a crash or a power cut can't lose it.
pub fn save_json(data: &Path, name: &str, what: &impl Serialize) -> Result<(), String> {
    use std::io::Write;
    let (file, new) = (data.join(name), data.join(format!("{name}.new")));
    let save = || {
        let text = serde_json::to_vec_pretty(what)?;
        let mut f = std::fs::File::create(&new)?;
        f.write_all(&text)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&new, &file)
    };
    save().map_err(|e: std::io::Error| format!("That could not be saved: {e}"))
}

/// Starts afresh if the file can't be read, and keeps what is in it beside the
/// new one, since the next save would replace it.
pub fn load_json<T: Default + serde::de::DeserializeOwned>(data: &Path, name: &str) -> T {
    let file = data.join(name);
    let Ok(read) = std::fs::read(&file) else {
        return T::default();
    };
    serde_json::from_slice(&read).unwrap_or_else(|_| {
        let _ = std::fs::rename(&file, data.join(format!("{name}.bad")));
        T::default()
    })
}

pub fn is_left_out(all: &[String], path: &str) -> bool {
    all.iter().any(|o| within(path, o))
}

/// A scan as the window should show it. The same one if nothing on this drive
/// is left out.
pub fn without(full: &Arc<Scanned>, root: &str, left_out: &[String]) -> Arc<Scanned> {
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    for path in left_out {
        if let Some(id) = lookup(&full.tree, root, path) {
            dirs.push(id);
        } else if let Some((id, name, bytes)) = file(&full.tree, root, path) {
            files.push((id, (name, bytes)));
        }
    }
    if dirs.is_empty() && files.is_empty() {
        return full.clone();
    }
    let mut shown = Scanned::clone(full);
    for (folder, one) in files {
        shown.tree.forget_files(folder, &[one]);
    }
    shown.tree.forget(&dirs);
    let total = |s: &Scanned| s.tree.dirs[0].total_bytes;
    shown.left_out = total(full).saturating_sub(total(&shown));
    Arc::new(shown)
}

/// A big file's folder, name and size.
fn file(tree: &Tree, root: &str, path: &str) -> Option<(u32, String, u64)> {
    let (up, name) = split(path)?;
    let id = lookup(tree, root, up)?;
    let files = tree
        .child_files(id)
        .iter()
        .map(|&f| &tree.files[f as usize]);
    files
        .map(|f| (id, tree.name_text(f.name), f.bytes))
        .find(|f| f.1.eq_ignore_ascii_case(name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use disklens_core::index::ScanInfo;
    use disklens_core::{scan, Progress, ScanOptions};

    #[test]
    fn what_is_left_out_counts_nowhere() {
        let root = std::env::temp_dir().join(format!("disklens-skip-{}", std::process::id()));
        let root = root.to_str().unwrap().to_string();
        std::fs::create_dir_all(format!("{root}\\a\\in")).unwrap();
        std::fs::create_dir_all(format!("{root}\\b")).unwrap();
        for (f, mb) in [
            ("a\\in\\x", 2),
            ("a\\y", 3),
            ("b\\z", 4),
            ("big", 5),
            ("small", 0),
        ] {
            std::fs::write(format!("{root}\\{f}"), vec![1; (mb << 20) + 9000]).unwrap();
        }
        let tree = scan(&root, &ScanOptions::default(), &Progress::default()).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
        let all = tree.dirs[0].total_bytes;
        let full = Arc::new(Scanned {
            info: ScanInfo::default(),
            tree,
            left_out: 0,
        });
        // The folder stands in for a whole drive.
        let root = "X:\\";
        let at = |p: &str| format!("{root}{p}");

        // Nothing to leave out here: the same scan, not a copy.
        let same = without(&full, root, &["Q:\\x".into(), at("gone")]);
        assert!(Arc::ptr_eq(&same, &full));
        // A folder inside another that is left out too, in either order.
        let (outer, inner) = (at("A"), at("a\\in"));
        for list in [vec![inner.clone(), outer.clone()], vec![outer, inner]] {
            let shown = without(&full, root, &list);
            assert_eq!(shown.left_out, (5 << 20) + 2 * 12288);
            assert_eq!(shown.tree.dirs[0].total_bytes, all - shown.left_out);
            assert_eq!(shown.tree.files.len(), 2);
        }
        let shown = without(&full, root, &[at("BIG"), at("b")]);
        assert_eq!(shown.left_out, (9 << 20) + 2 * 12288);
        assert_eq!(full.tree.dirs[0].total_bytes, all);
    }

    #[test]
    fn a_whole_drive_cannot_be_left_out() {
        let s = Settings {
            skip: vec!["E:\\".into(), "E:".into(), String::new(), "E:\\x".into()],
            ..Settings::default()
        };
        assert_eq!(s.left_out(), ["E:\\x"]);
        let windows = Settings {
            skip_windows: true,
            skip_downloads: true,
            ..Settings::default()
        };
        let all = windows.left_out();
        assert!(all.iter().any(|p| p.ends_with("pagefile.sys")));
        assert!(
            all.len() == 8 && all.iter().all(|p| p.as_bytes()[1] == b':'),
            "{all:?}"
        );
    }

    #[test]
    fn settings_survive_a_restart_and_odd_files() {
        let data = std::env::temp_dir().join(format!("disklens-set-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        assert_eq!(Settings::load(&data), Settings::default());
        let s = Settings {
            theme: "dark".into(),
            fast: true,
            skip: vec!["D:\\Games".into()],
            ..Settings::default()
        };
        s.save(&data).unwrap();
        assert_eq!(Settings::load(&data), s);
        // From another version: what is known still counts.
        std::fs::write(data.join(FILE), r#"{"map":"rings","new thing":[1]}"#).unwrap();
        assert_eq!(Settings::load(&data).map, "rings");
        std::fs::write(data.join(FILE), "{").unwrap();
        assert_eq!(Settings::load(&data), Settings::default());
        assert!(data.join("settings.json.bad").exists());
        std::fs::remove_dir_all(data).unwrap();
    }
}
