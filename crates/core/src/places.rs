//! Where Windows and the user keep things on this PC.

use std::collections::HashMap;

#[derive(Clone, Debug, Default)]
pub struct Places {
    pub home: String,
    pub local: String,
    pub roaming: String,
    pub program_data: String,
    pub temp: String,
    pub windows: String,
    pub documents: String,
    pub saved_games: String,
    pub programs: Vec<String>,
    /// Where shortcuts are: the desktop and the Start menu.
    pub shortcuts: Vec<String>,
    /// Settings that move a tool's cache somewhere else, such as `HF_HOME`.
    pub settings: HashMap<String, String>,
}

impl Places {
    pub fn of_this_pc() -> Self {
        let get = |k: &str| {
            std::env::var(k)
                .unwrap_or_default()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_string()
        };
        let mut programs: Vec<String> = ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"]
            .map(get)
            .to_vec();
        programs.retain(|p| !p.is_empty());
        programs.sort();
        programs.dedup();
        let settings = crate::clean::SETTINGS
            .iter()
            .map(|k| (k.to_string(), get(k)))
            .filter(|(_, v)| !v.is_empty())
            .collect();
        let local = get("LOCALAPPDATA");
        Places {
            home: get("USERPROFILE"),
            // The usual place, rather than TEMP, which some tools redirect.
            temp: if local.is_empty() {
                String::new()
            } else {
                format!("{local}\\Temp")
            },
            local,
            roaming: get("APPDATA"),
            program_data: get("ProgramData"),
            windows: get("SystemRoot"),
            documents: crate::installed::known_folder(&crate::installed::DOCUMENTS),
            saved_games: crate::installed::known_folder(&crate::installed::SAVED_GAMES),
            programs,
            shortcuts: crate::installed::SHORTCUTS
                .iter()
                .map(crate::installed::known_folder)
                .filter(|f| !f.is_empty())
                .collect(),
            settings,
        }
    }
}

/// `path` is `base` or somewhere inside it, ignoring case.
pub fn within(path: &str, base: &str) -> bool {
    if base.is_empty() {
        return false;
    }
    let (p, b) = (
        path.to_lowercase(),
        base.trim_end_matches('\\').to_lowercase(),
    );
    p == b
        || p.strip_prefix(&b)
            .is_some_and(|rest| rest.starts_with('\\'))
}
