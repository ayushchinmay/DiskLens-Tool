//! What is known about the scanned drives as a whole: which app each folder
//! belongs to, and what could be cleared. Working that out takes a second or
//! so, so it is kept until a scan or the user changes something.

use crate::store::{offers, Scanned, Store};
use disklens_core::apps::{self, Answers, App};
use disklens_core::clean::{lookup, Candidate, Safety};
use disklens_core::explain;
use disklens_core::installed::installed;
use disklens_core::places::{within, Places};
use disklens_core::{DirId, Tree};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub struct Facts {
    pub places: Places,
    pub apps: Vec<App>,
    pub offers: Vec<Candidate>,
}

/// What the facts were worked out from: each drive's letter and edition, the
/// user's own answers, and what they left out.
type Basis = (Vec<(String, u64)>, Answers, Vec<String>);

#[derive(Default)]
pub struct Kept(Mutex<Option<(Basis, Arc<Facts>)>>);

impl Kept {
    /// Works it out anew next time, such as after an app was uninstalled.
    pub fn clear(&self) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// Scanned drives that are connected, with the letter each has now.
pub fn scans(store: &Store) -> Vec<(String, Arc<Scanned>)> {
    let all = store.connected().into_iter();
    all.filter_map(|(v, d)| d.scanned.map(|s| (v.root, s)))
        .collect()
}

pub fn facts(store: &Store) -> Arc<Facts> {
    // Held throughout, so that many questions at once do the work only once.
    let mut kept = store.facts.0.lock().unwrap_or_else(|e| e.into_inner());
    let (mut drives, mut scans) = (Vec::new(), Vec::new());
    for (v, d) in store.connected() {
        if let Some(s) = d.scanned {
            drives.push((v.root.clone(), d.edition));
            scans.push((v.root, s));
        }
    }
    let basis: Basis = (drives, store.answers(), store.left_out());
    if let Some((_, facts)) = kept.as_ref().filter(|k| k.0 == basis) {
        return facts.clone();
    }
    let places = Places::of_this_pc();
    let (list, offers) = std::thread::scope(|t| {
        let (places, left_out) = (&places, &basis.2);
        let looking: Vec<_> = scans
            .iter()
            .map(|(root, s)| t.spawn(move || offers(&s.tree, root, places, left_out)))
            .collect();
        let list = installed(&places.program_data);
        let found = looking
            .into_iter()
            .flat_map(|l| l.join().unwrap_or_default())
            // The rest takes work to get back, so it is no free space.
            .filter(|c| c.safety == Safety::Safe && !c.admin);
        (list, found.collect::<Vec<_>>())
    });
    let trees: Vec<(&str, &Tree)> = scans.iter().map(|(r, s)| (r.as_str(), &s.tree)).collect();
    let apps = apps::apps(&trees, &places, &list, &basis.1);
    let facts = Arc::new(Facts {
        places,
        apps,
        offers,
    });
    *kept = Some((basis, facts.clone()));
    facts
}

/// An app's name, and where to find its picture.
#[derive(Serialize, Clone)]
pub struct Who {
    name: String,
    icons: Vec<String>,
}

impl From<&App> for Who {
    fn from(app: &App) -> Self {
        Who {
            name: app.name.clone(),
            icons: app.icons.clone(),
        }
    }
}

impl Facts {
    /// The app whose folder this is in.
    pub fn owner(&self, path: &str) -> Option<&App> {
        // Windows keeps these beside its folder.
        const BESIDE: &[&str] = &["pagefile.sys", "swapfile.sys", "hiberfil.sys"];
        let top = path.get(3..).unwrap_or("");
        if BESIDE.iter().any(|n| n.eq_ignore_ascii_case(top)) {
            return self.apps.iter().find(|a| a.kind == apps::Kind::Windows);
        }
        let spots = self
            .apps
            .iter()
            .flat_map(|a| a.spots.iter().map(move |s| (a, s)));
        let (app, _) = spots
            .filter(|(_, s)| within(path, &s.path))
            .max_by_key(|(_, s)| s.path.len())?;
        // In the temp folder, many apps use a folder of their own name.
        if within(path, &self.places.temp) {
            let inner = path.get(self.places.temp.len() + 1..);
            let first = inner.and_then(|i| i.split('\\').next());
            return first.and_then(|name| self.named(name)).or(Some(app));
        }
        Some(app)
    }

    /// An app with a folder of this name somewhere.
    fn named(&self, folder: &str) -> Option<&App> {
        let name = apps::key(folder);
        let leaf = |s: &apps::Spot| s.path.rsplit('\\').next().map(apps::key);
        self.apps.iter().find(|a| {
            a.kind != apps::Kind::Windows
                && name.len() >= 4
                && (apps::key(&a.name) == name
                    || a.spots.iter().any(|s| leaf(s).as_ref() == Some(&name)))
        })
    }

    pub fn who(&self, path: &str) -> Option<Who> {
        self.owner(path).map(Who::from)
    }

    /// Whose every folder of a drive is, as a place in [`Facts::apps`]. Much
    /// quicker than asking for one folder after another.
    pub fn owners(&self, root: &str, tree: &Tree) -> Vec<Option<u32>> {
        let mut own: HashMap<DirId, u32> = HashMap::new();
        for (n, app) in self.apps.iter().enumerate() {
            for s in &app.spots {
                if let Some(id) = lookup(tree, root, &s.path) {
                    own.insert(id, n as u32);
                }
            }
        }
        for &c in lookup(tree, root, &self.places.temp).map_or(&[][..], |t| tree.child_dirs(t)) {
            let app = self.named(&tree.name_text(tree.dirs[c as usize].name));
            let at = app.and_then(|a| self.apps.iter().position(|b| std::ptr::eq(a, b)));
            if let Some(n) = at {
                own.insert(c, n as u32);
            }
        }
        // A parent always comes before its children.
        let mut all: Vec<Option<u32>> = Vec::with_capacity(tree.dirs.len());
        for (id, d) in tree.dirs.iter().enumerate() {
            let above = all.get(d.parent as usize).copied().flatten();
            all.push(own.get(&(id as DirId)).copied().or(above));
        }
        all
    }
}

/// What the window says about one folder or file when it is pointed at.
#[derive(Serialize)]
pub struct About {
    app: Option<Who>,
    /// `app`, `game`, `tool`, `windows` or `unknown`
    kind: Option<&'static str>,
    what: String,
    advice: String,
    /// How much of it the Free up space page offers to clear.
    clear: u64,
    /// It lies inside something that page offers.
    offered: bool,
}

pub fn about(store: &Store, path: &str) -> Option<About> {
    let facts = facts(store);
    let scans = scans(store);
    let (root, s) = scans.iter().find(|s| within(path, &s.0))?;
    let (what, advice) = explain::about(&s.tree, root, path, &facts.places)?;
    let app = facts.owner(path);
    let inside = facts.offers.iter().filter(|o| within(&o.path, path));
    Some(About {
        kind: app.map(|a| word(a.kind)),
        app: app.map(Who::from),
        what,
        advice,
        clear: inside.map(|o| o.bytes).sum(),
        offered: facts.offers.iter().any(|o| within(path, &o.path)),
    })
}

pub fn word(kind: apps::Kind) -> &'static str {
    match kind {
        apps::Kind::App => "app",
        apps::Kind::Game => "game",
        apps::Kind::Tool => "tool",
        apps::Kind::Windows => "windows",
        apps::Kind::Unknown => "unknown",
    }
}
