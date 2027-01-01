//! Copies on the Files page: starts a check, says what it found so far, and
//! clears what the user picked.

use crate::facts::{facts, Who};
use crate::settings::is_left_out;
use crate::store::{Left, Moved, Store};
use crate::view::unix;
use disklens_core::apps::Role;
use disklens_core::clean::split;
use disklens_core::copies::{self, Check, Folder, Twins};
use disklens_core::kinds::{ending, is_picked, kind, Pattern};
use disklens_core::places::within;
use disklens_core::recycle::Recycler;
use disklens_core::scan::BIG_FILE;
use disklens_core::Volume;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// What a check looks at.
#[derive(Clone, Default, PartialEq, Serialize)]
pub struct Scope {
    /// Files on this drive and their copies anywhere, or nothing for every one.
    root: String,
    /// One type, or one ending such as `.mp4`, or nothing for every one.
    only: String,
}

impl Scope {
    pub fn new(root: &str, only: &str) -> Self {
        Scope {
            root: root.into(),
            only: only.into(),
        }
    }

    /// Whether it finds everything that `other` does.
    fn covers(&self, other: &Scope) -> bool {
        let end = other.only.strip_prefix('.');
        let type_fits = self.only.is_empty() || self.only == other.only;
        (self.root.is_empty() || self.root == other.root)
            && (type_fits || end.is_some_and(|e| kind(e) == self.only))
    }
}

/// The last check of each scope, which stay until the app closes.
#[derive(Default)]
pub struct Kept(Mutex<Vec<Last>>);

#[derive(Clone)]
struct Last {
    /// Counts up from one. The window has to name it to clear anything.
    number: u64,
    scope: Scope,
    running: bool,
    check: Arc<Check>,
}

impl Kept {
    fn lock(&self) -> MutexGuard<'_, Vec<Last>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The check to show for a scope. First one the user has just started for it,
    /// then the latest that went to the end, then the latest.
    fn about(&self, scope: &Scope) -> Option<Last> {
        let all = self.lock();
        let fits = all.iter().filter(|l| l.scope.covers(scope));
        fits.max_by_key(|l| {
            let stopped = l.check.stop.load(Relaxed);
            let started = l.running && !stopped && l.scope == *scope;
            (started, !l.running && !stopped, !stopped, l.number)
        })
        .cloned()
    }

    fn numbered(&self, number: u64) -> Option<Last> {
        self.lock().iter().find(|l| l.number == number).cloned()
    }
}

/// Compares the files on the scanned drives, in the background.
pub fn find(store: &Arc<Store>, scope: Scope) -> Result<(), String> {
    if store.progress().running {
        return Err("Wait for the clean-up to finish first.".into());
    }
    let check = Arc::new(Check::default());
    let number = {
        let mut all = store.copies.lock();
        let going = |l: &Last| l.running && !l.check.stop.load(Relaxed);
        if all.iter().any(|l| going(l) && l.scope == scope) {
            return Err("Already looking.".into());
        }
        // One at a time, and this is the one the user wants now.
        for l in all.iter().filter(|l| l.running) {
            l.check.stop.store(true, Relaxed);
        }
        let number = all.iter().map(|l| l.number).max().unwrap_or(0) + 1;
        all.retain(|l| l.running || l.scope != scope);
        all.push(Last {
            number,
            scope: scope.clone(),
            running: true,
            check: check.clone(),
        });
        number
    };
    let store = store.clone();
    std::thread::spawn(move || {
        let before = |l: &Last| l.running && l.number < number;
        while store.copies.lock().iter().any(before) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let run = std::panic::AssertUnwindSafe(|| look(&store, &scope, &check));
        if std::panic::catch_unwind(run).is_err() {
            // Part of a check proves nothing about what it did not finish, but
            // what it did find was compared in full.
            check.unread.fetch_add(1, Relaxed);
        }
        let mut all = store.copies.lock();
        for l in all.iter_mut().filter(|l| l.number == number) {
            l.running = false;
        }
    });
    Ok(())
}

fn look(store: &Store, scope: &Scope, check: &Check) {
    if check.stop.load(Relaxed) {
        return;
    }
    let facts = facts(store);
    let spots = facts.apps.iter().flat_map(|a| &a.spots);
    let programs: Vec<&str> = spots
        .filter(|s| s.role == Role::Program)
        .map(|s| s.path.as_str())
        .collect();
    let mut all = Vec::new();
    for (n, (v, d)) in (0..).zip(store.connected()) {
        if let Some(s) = d.scanned {
            // A drive that doesn't say which disk it is on gets its own reader.
            let disk = v.disk.unwrap_or(u32::MAX - n);
            all.extend(copies::folders(
                &s.tree,
                &v.root,
                disk,
                &facts.places,
                &programs,
            ));
        }
    }
    pick(&mut all, &scope.only);
    copies::find(&all, BIG_FILE, &scope.root, check);
}

/// Leaves out every file that is not of this type, before any is opened.
fn pick(all: &mut Vec<Folder>, only: &str) {
    for f in all.iter_mut() {
        f.names.retain(|n| is_picked(&ending(n), only));
    }
    all.retain(|f| !f.names.is_empty());
}

pub fn stop(store: &Store, number: u64) {
    if let Some(l) = store.copies.numbered(number) {
        l.check.stop.store(true, Relaxed);
    }
}

#[derive(Serialize)]
pub struct CopiesView {
    /// Which check this is, or zero if there was none yet.
    number: u64,
    /// What it looked at, which can be more than is shown.
    scope: Scope,
    /// What another check is looking at now, if there is one.
    busy: Option<Scope>,
    running: bool,
    /// The user stopped it, so there may be more.
    stopped: bool,
    step: u8,
    done: u64,
    total: u64,
    /// Files that could not be compared.
    unread: u64,
    sets: Vec<SetView>,
    count: usize,
    /// What all but one of each set use.
    extra: u64,
    /// How many copies cleared here can be put back, on every drive: with one
    /// picked, a copy on another can be cleared too.
    undo: usize,
}

/// Files with the same contents.
#[derive(Serialize)]
pub struct SetView {
    id: usize,
    name: String,
    length: u64,
    extra: u64,
    files: Vec<CopyView>,
}

#[derive(Serialize)]
pub struct CopyView {
    id: usize,
    path: String,
    bytes: u64,
    created: i64,
    app: Option<Who>,
    /// An app or a project may count on finding it there.
    needed: bool,
}

/// The sets with a file on `root`, or on any drive if that is empty, of the
/// type `only`, and with a name that fits `text`. Lists `most` of them and
/// counts the rest.
pub fn view(store: &Store, root: &str, text: &str, only: &str, most: usize) -> CopiesView {
    let asked = Scope::new(root, only);
    let last = store.copies.about(&asked);
    let Last {
        number,
        scope,
        running,
        check,
    } = last.unwrap_or_else(|| Last {
        number: 0,
        scope: asked,
        running: false,
        check: Arc::default(),
    });
    let other = |l: &&Last| l.running && l.number != number && !l.check.stop.load(Relaxed);
    let busy = store
        .copies
        .lock()
        .iter()
        .find(other)
        .map(|l| l.scope.clone());
    let left_out = store.left_out();
    let want = Pattern::new(text);
    let name = |path: &str| split(path).map_or(String::new(), |p| p.1.to_string());
    let (mut count, mut extra) = (0, 0);
    let mut picked: Vec<(usize, Twins)> = Vec::new();
    {
        let found = check.found.lock().unwrap_or_else(|e| e.into_inner());
        for (id, t) in found.iter().enumerate() {
            let here = |p: &str| root.is_empty() || within(p, root);
            let named = |p: &str| want.is_empty() || want.fits(&name(p));
            let picked_type = |p: &str| only.is_empty() || is_picked(&ending(&name(p)), only);
            let any = |fits: &dyn Fn(&str) -> bool| t.files.iter().any(|f| fits(&f.path));
            if any(&here) && any(&named) && any(&picked_type) {
                picked.push((id, t.clone()));
            }
        }
    }
    let mut sets = Vec::new();
    for (id, t) in picked {
        // Some may be gone by now. While the check runs they were just seen.
        let mut here: Vec<usize> = if running {
            (0..t.files.len()).collect()
        } else {
            t.here()
        };
        // Places the user has left out since.
        here.retain(|&n| !is_left_out(&left_out, &t.files[n].path));
        if here.len() < 2 {
            continue;
        }
        let bytes = here.iter().map(|&n| t.files[n].bytes);
        let spare = bytes.clone().sum::<u64>() - bytes.max().unwrap_or(0);
        count += 1;
        extra += spare;
        if sets.len() < most {
            sets.push((id, t, here, spare));
        }
    }
    let facts = (!sets.is_empty()).then(|| facts(store));
    let who = |path: &str| facts.as_ref().and_then(|f| f.who(path));
    let sets = sets
        .into_iter()
        .map(|(id, t, here, extra)| SetView {
            id,
            name: name(&t.files[here[0]].path),
            length: t.length,
            extra,
            files: here
                .into_iter()
                .map(|n| {
                    let f = &t.files[n];
                    CopyView {
                        id: n,
                        path: f.path.clone(),
                        bytes: f.bytes,
                        created: unix(f.created),
                        app: who(&f.path),
                        needed: f.needed,
                    }
                })
                .collect(),
        })
        .collect();
    let drives = disklens_core::list_volumes().into_iter();
    let undo = drives.map(|v| store.undoable(&v.root, &v.id, true)).sum();
    CopiesView {
        number,
        scope,
        busy,
        running,
        stopped: check.stop.load(Relaxed),
        step: check.step.load(Relaxed),
        done: check.done.load(Relaxed),
        total: check.total.load(Relaxed),
        unread: check.unread.load(Relaxed),
        sets,
        count,
        extra,
        undo,
    }
}

/// Moves the chosen files to the Recycle Bin, each as a set and a place in it.
pub fn clear(store: &Arc<Store>, number: u64, chosen: &[(usize, usize)]) -> Result<(), String> {
    let changed = || "The list has changed. Check it and try again.".to_string();
    let last = store.copies.numbered(number).ok_or_else(changed)?;
    if last.running || chosen.is_empty() {
        return Err(changed());
    }
    let mut jobs: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &(set, file) in chosen {
        jobs.entry(set).or_default().push(file);
    }
    let jobs: Vec<Job> = {
        let found = last.check.found.lock().unwrap_or_else(|e| e.into_inner());
        let all = jobs.into_iter().map(|(set, mut files)| {
            files.sort();
            files.dedup();
            let t = found.get(set)?;
            let known = files.iter().all(|&n| n < t.files.len());
            // The window never asks for this, and nothing would move.
            (known && files.len() < t.files.len()).then(|| (set, t.clone(), files))
        });
        all.collect::<Option<_>>().ok_or_else(changed)?
    };
    let paths = || {
        jobs.iter()
            .flat_map(|(_, t, files)| files.iter().map(|&n| t.files[n].path.as_str()))
    };
    let left_out = store.left_out();
    if paths().any(|p| is_left_out(&left_out, p)) {
        return Err(changed());
    }
    let mut drives = disklens_core::list_volumes();
    drives.retain(|v| paths().any(|p| within(p, &v.root)));
    let total = paths().count();
    let mine = drives.clone();
    store.start_cleaning(total, &mine, move |store| {
        clear_all(store, &last.check, &drives, jobs)
    })
}

/// A set by number, what is in it, and which files of it should go.
type Job = (usize, Twins, Vec<usize>);

fn clear_all(store: &Store, check: &Check, drives: &[Volume], jobs: Vec<Job>) {
    let bin = Recycler::new();
    let stop = || store.progress().stop;
    let mut gone: BTreeMap<usize, Vec<(String, u64)>> = BTreeMap::new();
    for (set, mut twins, files) in jobs {
        if stop() {
            break;
        }
        let title = |path: &str| split(path).map_or(path, |p| p.1).to_string();
        store.report(|p| p.now = title(&twins.files[files[0]].path));
        let mut went = |f: &copies::Twin, result: Result<String, String>| {
            let drive = drives.iter().position(|v| within(&f.path, &v.root));
            match (result, drive) {
                (Ok(in_bin), Some(n)) => {
                    // Saved once more at the end, where a problem is told.
                    let _ = store.keep_moved(|all| {
                        all.push(Moved {
                            drive: drives[n].root.clone(),
                            volume: drives[n].id.clone(),
                            title: title(&f.path),
                            place: f.path.clone(),
                            in_bin,
                            copy: true,
                        })
                    });
                    gone.entry(n).or_default().push((f.path.clone(), f.bytes));
                    store.report(|p| {
                        p.moved += f.bytes;
                        p.count += 1;
                    });
                }
                (result, _) => {
                    let why = result.err().unwrap_or_default();
                    store.report(|p| {
                        p.left.push(Left {
                            title: title(&f.path),
                            path: f.path.clone(),
                            why,
                            bytes: f.bytes,
                        })
                    });
                }
            }
            store.report(|p| p.done += 1);
        };
        match &bin {
            Ok(bin) => twins.clear(&files, bin, &stop, went),
            Err(e) => files
                .iter()
                .for_each(|&n| went(&twins.files[n], Err(e.to_string()))),
        }
        // Whatever turned out to differ is gone from the list.
        let mut found = check.found.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = found.get_mut(set) {
            *t = twins;
        }
    }
    let ids: Vec<String> = gone.keys().map(|&n| drives[n].id.clone()).collect();
    for (n, files) in gone {
        store.forget(&drives[n], files);
    }
    store.save_scans(ids.iter());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// A store of its own, and a folder with throwaway files in it.
    fn world(name: &str) -> (Arc<Store>, PathBuf) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("test-worlds")
            .join(format!("app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::create_dir_all(dir.join("x")).unwrap();
        (Arc::new(Store::new(dir.join("data"))), dir)
    }

    fn check(store: &Store, dir: &Path, names: &[&str]) {
        let folder = copies::Folder {
            path: dir.join("x").to_str().unwrap().into(),
            disk: 0,
            names: names.iter().map(|n| n.to_string()).collect(),
            project: false,
        };
        let check = keep(store, "", false);
        copies::find(&[folder], 1, "", &check);
    }

    fn keep(store: &Store, only: &str, running: bool) -> Arc<Check> {
        let check: Arc<Check> = Arc::default();
        let mut all = store.copies.lock();
        let number = all.iter().map(|l| l.number).max().unwrap_or(0) + 1;
        all.push(Last {
            number,
            scope: Scope::new("", only),
            running,
            check: check.clone(),
        });
        check
    }

    fn done(store: &Store) -> crate::store::Cleaning {
        while store.progress().running {
            std::thread::sleep(Duration::from_millis(20));
        }
        store.progress()
    }

    #[test]
    fn picked_copies_go_and_come_back() {
        let (store, dir) = world("copies");
        for n in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.join("x").join(n), [5; 9000]).unwrap();
        }
        check(&store, &dir, &["a.txt", "b.txt", "c.txt"]);
        let root = dir.to_str().unwrap()[..3].to_string();
        let seen = view(&store, &root, "", "", 10);
        assert_eq!((seen.count, seen.sets[0].files.len()), (1, 3));
        assert_eq!(seen.undo, 0);
        assert_eq!(view(&store, "?:\\", "", "", 10).count, 0);
        assert_eq!(view(&store, "", "B.*", "", 10).count, 1);
        assert_eq!(view(&store, "", "z", "", 10).count, 0);
        assert!(view(&store, "", "", "", 0).sets.is_empty());

        // Another list, everything, or something that isn't there.
        let number = seen.number;
        for (n, chosen) in [
            (number + 1, vec![(0, 1)]),
            (number, vec![]),
            (number, vec![(0, 0), (0, 1), (0, 2)]),
            (number, vec![(0, 7)]),
            (number, vec![(3, 0)]),
        ] {
            assert!(clear(&store, n, &chosen).is_err(), "{chosen:?}");
        }
        clear(&store, number, &[(0, 1), (0, 2)]).unwrap();
        let how = done(&store);
        assert_eq!((how.count, how.left.len(), how.done), (2, 0, 2));
        assert_eq!(how.moved, 2 * seen.sets[0].files[1].bytes);
        let left = || std::fs::read_dir(dir.join("x")).unwrap().count();
        assert_eq!(left(), 1);
        // One alone is no copy any more.
        let seen = view(&store, "", "", "", 10);
        assert_eq!((seen.count, seen.undo), (0, 2));
        // Also with another drive picked.
        assert_eq!(view(&store, "?:\\", "", "", 10).undo, 2);

        // Something from the other page stays in the bin, and so does its note.
        let _ = store.keep_moved(|all| {
            all.push(Moved {
                drive: root.clone(),
                volume: String::new(),
                title: "Cache".into(),
                place: String::new(),
                in_bin: dir.join("data").to_str().unwrap().into(),
                copy: false,
            })
        });
        let (back, kept) = store.put_back(std::slice::from_ref(&root), true).unwrap();
        assert_eq!((back, kept.len(), left()), (2, 0, 3));
        assert_eq!(store.undoable(&root, "", true), 0);
        assert_eq!(store.undoable(&root, "", false), 1);
        // And what came back is in the list again.
        assert_eq!(view(&store, "", "", "", 10).sets[0].files.len(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_picked_type_shows_and_reads_nothing_else() {
        let (store, dir) = world("types");
        let all = ["a.jpg", "b.PNG", "c.mp4", "d.mp4", "e", "f"];
        for (n, name) in all.iter().enumerate() {
            std::fs::write(dir.join("x").join(name), [n as u8 / 2; 9000]).unwrap();
        }
        check(&store, &dir, &all);
        let sets = |only: &str| -> Vec<String> {
            let v = view(&store, "", "", only, 10);
            v.sets.into_iter().map(|s| s.name).collect()
        };
        assert_eq!(sets("").len(), 3);
        assert_eq!(sets("Pictures"), ["a.jpg"]);
        assert_eq!(sets(".png"), ["a.jpg"]);
        assert_eq!(sets(".mp4"), ["c.mp4"]);
        assert_eq!(sets("."), ["e"]);
        assert!(sets("Documents").is_empty());

        let folder = |names: &[&str]| Folder {
            path: String::new(),
            disk: 0,
            names: names.iter().map(|n| n.to_string()).collect(),
            project: false,
        };
        let mut folders = vec![folder(&all), folder(&["g.txt"])];
        pick(&mut folders, "Pictures");
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].names, ["a.jpg", "b.PNG"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_type_has_a_check_of_its_own() {
        let (store, dir) = world("checks");
        let shown = |only: &str| view(&store, "", "", only, 10).number;
        assert_eq!((shown(""), shown("Videos")), (0, 0));
        keep(&store, "Videos", false);
        // It says nothing about the rest, but all about one kind of video.
        assert_eq!((shown(""), shown("Pictures")), (0, 0));
        assert_eq!((shown("Videos"), shown(".mp4")), (1, 1));
        let all = keep(&store, "", true);
        // What is known already stays in sight while everything is compared.
        assert_eq!((shown(""), shown("Pictures"), shown("Videos")), (2, 2, 1));
        all.stop.store(true, Relaxed);
        assert_eq!((shown(""), shown("Pictures"), shown("Videos")), (2, 2, 1));
        assert!(clear(&store, 2, &[(0, 0)]).is_err(), "still running");

        let pictures = keep(&store, "Pictures", true);
        let seen = view(&store, "", "", "Videos", 10);
        assert_eq!(
            (seen.number, seen.busy.map(|b| b.only)),
            (1, Some("Pictures".into()))
        );
        // A new one stops what is running, and waits for it to end.
        assert!(find(&store, Scope::new("", "Pictures")).is_err());
        find(&store, Scope::new("", "Videos")).unwrap();
        assert!(pictures.stop.load(Relaxed));
        let running = |n: u64| store.copies.numbered(n).is_some_and(|l| l.running);
        std::thread::sleep(Duration::from_millis(100));
        assert!(running(4));
        for l in store.copies.lock().iter_mut().filter(|l| l.number < 4) {
            l.running = false;
        }
        while running(4) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!((shown("Videos"), shown("Pictures")), (4, 3));
        // Everything again, to the end, answers for every type.
        keep(&store, "", false);
        assert_eq!((shown("Videos"), shown("Pictures")), (5, 5));
        // Until the user looks again at one of them.
        keep(&store, "Videos", true);
        assert_eq!((shown("Videos"), shown(".mp4"), shown("")), (6, 5, 5));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_wider_check_answers_for_a_narrower_one() {
        let covers =
            |a: (&str, &str), b: (&str, &str)| Scope::new(a.0, a.1).covers(&Scope::new(b.0, b.1));
        let all = ("", "");
        for narrow in [all, ("E:\\", ""), ("", "Videos"), ("E:\\", ".mp4")] {
            assert!(covers(all, narrow) && covers(narrow, narrow), "{narrow:?}");
            assert!(narrow == all || !covers(narrow, all), "{narrow:?}");
        }
        assert!(covers(("E:\\", ""), ("E:\\", "Videos")));
        assert!(covers(("", "Videos"), ("E:\\", ".mp4")));
        assert!(!covers(("E:\\", ""), ("D:\\", "")));
        assert!(!covers(("E:\\", ""), ("", "Videos")));
        assert!(!covers(("", "Videos"), ("E:\\", "")));
        assert!(!covers(("", ".mp4"), ("", "Videos")));
    }

    #[test]
    fn a_list_from_an_older_version_can_still_be_put_back() {
        let (_, dir) = world("older");
        let old = r#"[{"drive":"E:\\","title":"t","place":"E:\\t","in_bin":"IN"}]"#;
        let here = dir.join("x").to_str().unwrap().replace('\\', "\\\\");
        std::fs::write(dir.join("data\\moved.json"), old.replace("IN", &here)).unwrap();
        let store = Store::new(dir.join("data"));
        assert_eq!(store.undoable("E:\\", "", false), 1);
        assert_eq!(store.undoable("E:\\", "", true), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
