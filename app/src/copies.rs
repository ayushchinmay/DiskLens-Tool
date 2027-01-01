//! Copies on the Files page: starts a check, says what it found so far, and
//! clears what the user picked.

use crate::facts::{facts, Who};
use crate::store::{Left, Moved, Store};
use crate::view::unix;
use disklens_core::apps::Role;
use disklens_core::clean::split;
use disklens_core::copies::{self, Check, Twins};
use disklens_core::kinds::Pattern;
use disklens_core::places::within;
use disklens_core::recycle::Recycler;
use disklens_core::scan::BIG_FILE;
use disklens_core::Volume;
use serde::Serialize;
use std::collections::BTreeMap;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, MutexGuard};

/// The last check, which stays until the next one or until the app closes.
#[derive(Default)]
pub struct Kept(Mutex<Last>);

#[derive(Clone, Default)]
struct Last {
    /// Zero before the first. The window has to name it to clear anything.
    number: u64,
    running: bool,
    check: Arc<Check>,
}

impl Kept {
    fn lock(&self) -> MutexGuard<'_, Last> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// Compares the files on every scanned drive, in the background.
pub fn find(store: &Arc<Store>) -> Result<(), String> {
    let check = Arc::new(Check::default());
    {
        let mut last = store.copies.lock();
        if last.running {
            return Err("Already looking.".into());
        }
        if store.progress().running {
            return Err("Wait for the clean-up to finish first.".into());
        }
        *last = Last {
            number: last.number + 1,
            running: true,
            check: check.clone(),
        };
    }
    let store = store.clone();
    std::thread::spawn(move || {
        let run = std::panic::AssertUnwindSafe(|| look(&store, &check));
        if std::panic::catch_unwind(run).is_err() {
            // Part of a check proves nothing about what it did not finish, but
            // what it did find was compared in full.
            check.unread.fetch_add(1, Relaxed);
        }
        store.copies.lock().running = false;
    });
    Ok(())
}

fn look(store: &Store, check: &Check) {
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
    copies::find(&all, BIG_FILE, check);
}

pub fn stop(store: &Store) {
    store.copies.lock().check.stop.store(true, Relaxed);
}

#[derive(Serialize)]
pub struct CopiesView {
    /// Which check this is, or zero if there was none yet.
    number: u64,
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
    /// How many copies cleared here can be put back.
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
    modified: i64,
    app: Option<Who>,
    /// An app or a project may count on finding it there.
    needed: bool,
}

/// The sets with a file on `root`, or on any drive if that is empty, and with
/// a name that fits `text`. Lists `most` of them and counts the rest.
pub fn view(store: &Store, root: &str, text: &str, most: usize) -> CopiesView {
    let Last {
        number,
        running,
        check,
    } = store.copies.lock().clone();
    let want = Pattern::new(text);
    let name = |path: &str| split(path).map_or(String::new(), |p| p.1.to_string());
    let (mut count, mut extra) = (0, 0);
    let mut picked: Vec<(usize, Twins)> = Vec::new();
    {
        let found = check.found.lock().unwrap_or_else(|e| e.into_inner());
        for (id, t) in found.iter().enumerate() {
            let here = |p: &str| root.is_empty() || within(p, root);
            let named = |p: &str| want.is_empty() || want.fits(&name(p));
            if t.files.iter().any(|f| here(&f.path)) && t.files.iter().any(|f| named(&f.path)) {
                picked.push((id, t.clone()));
            }
        }
    }
    let mut sets = Vec::new();
    for (id, t) in picked {
        // Some may be gone by now. While the check runs they were just seen.
        let here: Vec<usize> = if running {
            (0..t.files.len()).collect()
        } else {
            t.here()
        };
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
                        modified: unix(f.modified),
                        app: who(&f.path),
                        needed: f.needed,
                    }
                })
                .collect(),
        })
        .collect();
    let drives = disklens_core::list_volumes().into_iter();
    let undo = drives
        .filter(|v| root.is_empty() || v.root == root)
        .map(|v| store.undoable(&v.root, true))
        .sum();
    CopiesView {
        number,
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
    let last = store.copies.lock().clone();
    if last.running || last.number != number || chosen.is_empty() {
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
                    store.keep_moved(|all| {
                        all.push(Moved {
                            drive: drives[n].root.clone(),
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
    use std::time::Duration;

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
        let mut last = store.copies.lock();
        last.number += 1;
        last.check = Arc::default();
        copies::find(&[folder], 1, &last.check);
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
        let seen = view(&store, &root, "", 10);
        assert_eq!((seen.count, seen.sets[0].files.len()), (1, 3));
        assert_eq!(seen.undo, 0);
        assert_eq!(view(&store, "?:\\", "", 10).count, 0);
        assert_eq!(view(&store, "", "B.*", 10).count, 1);
        assert_eq!(view(&store, "", "z", 10).count, 0);
        assert!(view(&store, "", "", 0).sets.is_empty());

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
        let seen = view(&store, "", "", 10);
        assert_eq!((seen.count, seen.undo), (0, 2));

        // Something from the other page stays in the bin, and so does its note.
        store.keep_moved(|all| {
            all.push(Moved {
                drive: root.clone(),
                title: "Cache".into(),
                place: String::new(),
                in_bin: dir.join("data").to_str().unwrap().into(),
                copy: false,
            })
        });
        let (back, kept) = store.put_back(std::slice::from_ref(&root), true).unwrap();
        assert_eq!((back, kept.len(), left()), (2, 0, 3));
        assert_eq!(store.undoable(&root, true), 0);
        assert_eq!(store.undoable(&root, false), 1);
        // And what came back is in the list again.
        assert_eq!(view(&store, "", "", 10).sets[0].files.len(), 3);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_list_from_an_older_version_can_still_be_put_back() {
        let (_, dir) = world("older");
        let old = r#"[{"drive":"E:\\","title":"t","place":"E:\\t","in_bin":"IN"}]"#;
        let here = dir.join("x").to_str().unwrap().replace('\\', "\\\\");
        std::fs::write(dir.join("data\\moved.json"), old.replace("IN", &here)).unwrap();
        let store = Store::new(dir.join("data"));
        assert_eq!(store.undoable("E:\\", false), 1);
        assert_eq!(store.undoable("E:\\", true), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
