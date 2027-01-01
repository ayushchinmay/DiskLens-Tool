//! Uninstalling an app. Its own uninstaller does that. Afterwards the window
//! shows what it left behind, and the user picks what goes to the Recycle Bin.
//! The window names an app by the token it was given, and a leftover by number.

use crate::facts::{self, facts};
use crate::fast::{launch, Fault, Owned};
use crate::settings::is_left_out;
use crate::store::{Store, CHANGED};
use disklens_core::apps::{key, App, Kind};
use disklens_core::installed::{self, installed, Installed, Source};
use disklens_core::places::{within, Places};
use disklens_core::recycle::Recycler;
use disklens_core::uninstall::{self, Left, Sort, Way};
use disklens_core::{list_volumes, Volume};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

/// What is being uninstalled. One thing at a time.
#[derive(Default)]
pub struct Kept(Mutex<Option<Arc<Job>>>);

struct Job {
    number: u64,
    item: Installed,
    /// Its uninstaller, if that is a program of its own.
    process: Mutex<Option<Owned>>,
    /// What the window was shown, which it can only name by number.
    left: Mutex<Vec<Left>>,
}

impl Kept {
    fn start(&self, item: Installed, process: Option<Owned>) -> u64 {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let number = NEXT.fetch_add(1, Relaxed);
        let job = Job {
            number,
            item,
            process: Mutex::new(process),
            left: Mutex::default(),
        };
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(job));
        number
    }

    fn job(&self, number: u64) -> Result<Arc<Job>, String> {
        let job = self.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        Ok(job.filter(|j| j.number == number).ok_or(CHANGED)?)
    }
}

// ---- what can be uninstalled ----

#[derive(Serialize)]
pub struct ItemView {
    token: String,
    name: String,
    /// `own`, `windows`, `missing`, `steam` or `epic`
    way: &'static str,
    /// Other apps may not run without it.
    shared: bool,
}

/// What an app on the Apps page lets you uninstall, its namesake first.
pub fn items(app: &App, places: &Places) -> Vec<ItemView> {
    if app.kind == Kind::Windows {
        return Vec::new();
    }
    // Games are in Windows' list as well. Where they came from knows them best.
    let (games, rest): (Vec<_>, Vec<_>) =
        (app.items.iter()).partition(|i| matches!(i.source, Source::Steam | Source::Epic));
    let mut seen = HashSet::new();
    let mut all: Vec<ItemView> = games
        .into_iter()
        .chain(rest)
        .filter(|i| seen.insert(key(&i.name)))
        .filter_map(|i| {
            let way = match uninstall::way(i, places) {
                Way::Own { .. } => "own",
                Way::Windows => "windows",
                Way::Missing => "missing",
                Way::Steam(_) => "steam",
                Way::Epic => "epic",
                Way::Stays => return None,
            };
            Some(ItemView {
                token: i.listed.to_string(),
                name: i.name.clone(),
                way,
                shared: uninstall::is_shared(&i.name),
            })
        })
        .collect();
    all.sort_by_key(|i| (key(&i.name) != key(&app.name), i.name.to_lowercase()));
    all
}

// ---- its own uninstaller ----

/// Starts whatever uninstalls it, in front of the window `owner`.
pub fn start(store: &Store, token: &str, owner: isize) -> Result<u64, String> {
    let facts = facts(store);
    let mut all = facts.apps.iter().flat_map(|a| &a.items);
    let known = all.find(|i| i.listed.to_string() == token).ok_or(CHANGED)?;
    // An update may have changed how, or it is gone already.
    let (item, process) = match installed::again(known) {
        Some(i) => (i.clone(), begin(&i, &facts.places, owner)?),
        None => (known.clone(), None),
    };
    Ok(store.uninstalling.start(item, process))
}

fn begin(item: &Installed, places: &Places, owner: isize) -> Result<Option<Owned>, String> {
    let tools = format!("{}\\System32", places.windows);
    let run = |program: &str, words: &str| {
        launch(owner, "", program, words, &tools).map_err(|e| match e {
            Fault::Failed(why) => format!("Its uninstaller did not start. {why}"),
            _ => "Windows was told not to allow it, so nothing was uninstalled.".into(),
        })
    };
    match uninstall::way(item, places) {
        Way::Own { program, words } => run(&program, &words),
        Way::Windows => crate::start("ms-settings:appsfeatures").map(|_| None),
        Way::Missing => run(&format!("{tools}\\control.exe"), "appwiz.cpl").map(|_| None),
        Way::Steam(id) => crate::start(&format!("steam://uninstall/{id}")).map(|_| None),
        Way::Epic => Ok(None),
        Way::Stays => Err("Its maker says that it has to stay.".into()),
    }
}

#[derive(Serialize)]
pub struct State {
    /// It is no longer installed.
    gone: bool,
    /// The uninstaller is still at work, as far as that can be told.
    open: bool,
}

pub fn state(store: &Store, number: u64) -> Result<State, String> {
    let job = store.uninstalling.job(number)?;
    let process = job.process.lock().unwrap_or_else(|e| e.into_inner());
    Ok(State {
        gone: !job.item.listed.is_there(),
        open: process.as_ref().is_some_and(Owned::is_running),
    })
}

// ---- what it left ----

#[derive(Serialize)]
pub struct LeftView {
    path: String,
    /// `program`, `data`, `unsure`, `admin` or `yours`. Only the first two can go.
    sort: &'static str,
    why: &'static str,
    bytes: u64,
}

pub fn left_behind(store: &Arc<Store>, number: u64) -> Result<Vec<LeftView>, String> {
    let job = store.uninstalling.job(number)?;
    if job.item.listed.is_there() {
        return Err(format!("{} is still installed.", job.item.name));
    }
    store.catch_up();
    // Who owns what has changed, even where no folder did.
    store.facts.clear();
    let places = Places::of_this_pc();
    let still = installed(&places.program_data);
    let scans = facts::scans(store);
    let trees: Vec<_> = scans.iter().map(|(r, s)| (r.as_str(), &s.tree)).collect();
    let mut left = uninstall::left_behind(&trees, &places, &store.answers(), &job.item, &still);
    let out = store.left_out();
    left.retain(|l| !is_left_out(&out, &l.path) && !out.iter().any(|o| within(o, &l.path)));
    let view = |l: &Left| LeftView {
        path: l.path.clone(),
        sort: match l.sort {
            Sort::Program => "program",
            Sort::Data => "data",
            Sort::Unsure => "unsure",
            Sort::Admin => "admin",
            Sort::Yours => "yours",
        },
        why: l.why,
        bytes: l.bytes,
    };
    let views = left.iter().map(view).collect();
    *job.left.lock().unwrap_or_else(|e| e.into_inner()) = left;
    Ok(views)
}

/// Moves the chosen leftovers to the Recycle Bin, one at a time.
pub fn clear(store: &Arc<Store>, number: u64, chosen: &[usize]) -> Result<(), String> {
    let job = store.uninstalling.job(number)?;
    let mut left = job.left.lock().unwrap_or_else(|e| e.into_inner());
    let some: Vec<Left> = chosen
        .iter()
        .filter_map(|&n| left.get(n).cloned())
        .collect();
    if some.is_empty() || some.len() != chosen.len() {
        return Err(CHANGED.into());
    }
    let mut drives = list_volumes();
    drives.retain(|v| some.iter().any(|l| within(&l.path, &v.root)));
    let (mine, item) = (drives.clone(), job.item.clone());
    store.start_cleaning(some.len(), &mine, move |store| {
        clear_all(store, &item, &drives, some)
    })?;
    // Used up, so that nothing can be sent twice.
    left.clear();
    Ok(())
}

fn clear_all(store: &Store, item: &Installed, drives: &[Volume], some: Vec<Left>) {
    let places = Places::of_this_pc();
    let still = installed(&places.program_data);
    let bin = Recycler::new().map_err(|e| e.to_string());
    let mut gone: BTreeMap<usize, Vec<(String, u64)>> = BTreeMap::new();
    // One name for all of it, so that it counts as one thing to put back.
    let title = format!("{} leftovers", item.name);
    for l in some {
        if store.progress().stop {
            break;
        }
        store.report(|p| p.now = l.path.clone());
        let result = uninstall::ready(&l, item, &still, &places)
            .and_then(|_| bin.as_ref().map_err(String::clone))
            .and_then(|b| b.recycle(&l.path).map_err(|e| e.to_string()));
        let drive = drives.iter().position(|v| within(&l.path, &v.root));
        let on = drive.map(|n| &drives[n]);
        if store.went(on, &title, &l.path, l.bytes, false, result) {
            gone.entry(drive.unwrap_or(0))
                .or_default()
                .push((l.path, l.bytes));
        }
    }
    store.forget_all(drives, gone);
}

#[cfg(test)]
mod tests {
    use super::*;
    use disklens_core::installed::Listed;

    fn item(name: &str, source: Source) -> Installed {
        Installed {
            name: name.into(),
            source,
            steam_id: "42".into(),
            listed: Listed::Note(format!("{source:?} {name}")),
            ..Default::default()
        }
    }

    #[test]
    fn a_game_listed_twice_is_offered_once() {
        let app = |kind, items| App {
            name: "Cool Game".into(),
            maker: String::new(),
            kind,
            parts: Vec::new(),
            items,
            icons: Vec::new(),
            spots: Vec::new(),
            bytes: 0,
            newest: 0,
        };
        let common = Installed {
            steam_id: "228980".into(),
            ..item("Shared parts", Source::Steam)
        };
        let all = vec![
            item("A Cool Tool", Source::Windows),
            item("Cool Game", Source::Windows),
            item("Cool Game", Source::Steam),
            common,
        ];
        let places = Places::default();
        let got = items(&app(Kind::Game, all.clone()), &places);
        let short: Vec<_> = got.iter().map(|i| (i.name.as_str(), i.way)).collect();
        assert_eq!(short, [("Cool Game", "steam"), ("A Cool Tool", "windows")]);
        assert!(items(&app(Kind::Windows, all), &places).is_empty());
    }

    #[test]
    fn only_what_was_shown_last_can_go() {
        let data = std::env::temp_dir().join(format!("disklens-left-{}", std::process::id()));
        let store = Arc::new(Store::new(data));
        let gone = item("Cool Notes", Source::Windows);
        let first = store.uninstalling.start(gone.clone(), None);
        assert!(state(&store, first).unwrap().gone);
        assert!(clear(&store, first, &[0]).is_err(), "nothing was shown");
        let second = store.uninstalling.start(gone, None);
        assert!(state(&store, first).is_err() && state(&store, second).is_ok());
        assert!(!store.progress().running);
    }

    #[test]
    fn notices_when_a_program_ends() {
        let tools = format!("{}\\System32", std::env::var("SystemRoot").unwrap());
        let run =
            |file: &str, words: &str| launch(0, "", &format!("{tools}\\{file}"), words, &tools);
        let p = run("rundll32.exe", "").ok().flatten().unwrap();
        let start = std::time::Instant::now();
        while p.is_running() && start.elapsed().as_secs() < 20 {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(!p.is_running());
        assert!(matches!(run("no such.exe", ""), Err(Fault::Failed(_))));
    }
}
