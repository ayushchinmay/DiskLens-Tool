//! What is new on a drive, and what grew or shrank since an earlier scan.
//!
//! Both start as an amount per folder. [`pick`] then finds the folders that
//! best tell where it went: deep enough to mean something, without turning one
//! download into fifty rows.

use crate::clean::join;
use crate::explain::is_shelf;
use crate::places::Places;
use crate::tree::{DirId, Tree, NO_PARENT};
use std::collections::HashMap;
use std::ops::Range;

/// Smaller changes are only added up.
pub const WORTH_TELLING: u64 = 50 << 20;

/// Files that appeared, gathered under the folder that says the most.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fresh {
    pub path: String,
    pub bytes: u64,
    pub files: usize,
    /// Names of the biggest few.
    pub biggest: Vec<String>,
    /// When the last one appeared, in Windows file time.
    pub newest: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub delta: i64,
    /// `None` when it was not there, or under 10 MB.
    pub before: Option<u64>,
    /// `None` when it is gone.
    pub after: Option<u64>,
    /// The change is outside the folders listed below this one.
    pub loose: bool,
}

/// Files of 1 MB or more that appeared on the drive between two moments, in
/// Windows file time. Returns their full size too. `None` if the scan has no
/// dates.
pub fn fresh(tree: &Tree, root: &str, p: &Places, when: Range<i64>) -> Option<(u64, Vec<Fresh>)> {
    if !tree.files.is_empty() && tree.files.iter().all(|f| f.created == 0) {
        return None;
    }
    let new = |f: u32| when.contains(&tree.files[f as usize].created);
    let mut sums = vec![0u64; tree.dirs.len()];
    for f in tree.files.iter().filter(|f| when.contains(&f.created)) {
        sums[f.parent as usize] += f.bytes;
    }
    // A parent always comes before its children.
    for i in (1..sums.len()).rev() {
        sums[tree.dirs[i].parent as usize] += sums[i];
    }
    let worth = |i: &usize| *i == 0 || sums[*i] >= WORTH_TELLING;
    let mut ids: HashMap<String, DirId> = HashMap::new();
    let mut amounts = Amounts::default();
    for i in (0..sums.len()).filter(worth) {
        let path = below(tree, i as DirId);
        ids.insert(path.to_lowercase(), i as DirId);
        amounts.add(path, sums[i] as i64);
    }
    let picked = pick(&amounts, root, p);
    // Folders with rows of their own are left out of the one around them.
    let taken: Vec<DirId> = picked.iter().map(|r| ids[&r.path.to_lowercase()]).collect();
    let rows = picked
        .iter()
        .zip(&taken)
        .map(|(r, &id)| {
            let (mut files, mut stack) = (Vec::new(), vec![id]);
            while let Some(at) = stack.pop() {
                files.extend(tree.child_files(at).iter().copied().filter(|&f| new(f)));
                let inner = tree.child_dirs(at).iter().copied();
                stack.extend(inner.filter(|c| !r.loose || !taken.contains(c)));
            }
            files.sort_by_key(|&f| std::cmp::Reverse(tree.files[f as usize].bytes));
            let of = |f: &u32| &tree.files[*f as usize];
            Fresh {
                path: full(root, &r.path),
                bytes: r.amount as u64,
                files: files.len(),
                biggest: files
                    .iter()
                    .take(3)
                    .map(|f| tree.name_text(of(f).name))
                    .collect(),
                newest: files.iter().map(|f| of(f).created).max().unwrap_or(0),
            }
        })
        .collect();
    Some((sums[0], rows))
}

/// Compares a drive with the folder sizes of an earlier scan.
pub fn compare(before: &[(String, u64)], tree: &Tree, root: &str, p: &Places) -> Vec<Change> {
    let old: HashMap<String, (&String, u64)> = before
        .iter()
        .map(|(path, bytes)| (path.to_lowercase(), (path, *bytes)))
        .collect();
    let mut now: HashMap<String, u64> = HashMap::new();
    let mut amounts = Amounts::default();
    // Only folders that were noted before, or are big enough to be news.
    let mut stack = vec![(0 as DirId, String::new())];
    while let Some((id, path)) = stack.pop() {
        let bytes = tree.dirs[id as usize].total_bytes;
        let was = old.get(&path.to_lowercase()).map_or(0, |o| o.1);
        now.insert(path.to_lowercase(), bytes);
        for &c in tree.child_dirs(id) {
            let name = tree.name_text(tree.dirs[c as usize].name);
            let inner = format!("{path}\\{name}");
            let noted = old.contains_key(&inner.to_lowercase());
            if noted || tree.dirs[c as usize].total_bytes >= crate::history::WORTH_KEEPING {
                stack.push((c, inner));
            }
        }
        amounts.add(path, bytes as i64 - was as i64);
    }
    for (path, bytes) in before {
        if !now.contains_key(&path.to_lowercase()) {
            amounts.add(path.clone(), -(*bytes as i64));
        }
    }
    let mut out: Vec<Change> = pick(&amounts, root, p)
        .into_iter()
        .map(|r| {
            let low = r.path.to_lowercase();
            Change {
                path: full(root, &r.path),
                delta: r.amount,
                before: old.get(&low).map(|o| o.1),
                after: now.get(&low).copied(),
                loose: r.loose,
            }
        })
        .collect();
    out.sort_by_key(|c| std::cmp::Reverse(c.delta.unsigned_abs()));
    out
}

#[derive(Default)]
struct Amounts {
    of: HashMap<String, (String, i64)>,
    inside: HashMap<String, Vec<String>>,
}

impl Amounts {
    fn add(&mut self, path: String, amount: i64) {
        let low = path.to_lowercase();
        if let Some((up, _)) = low.rsplit_once('\\') {
            self.inside
                .entry(up.to_string())
                .or_default()
                .push(low.clone());
        }
        self.of.insert(low, (path, amount));
    }
}

struct Picked {
    path: String,
    amount: i64,
    loose: bool,
}

/// Walks down from the root for as long as the folders inside explain it better.
fn pick(all: &Amounts, root: &str, p: &Places) -> Vec<Picked> {
    let least = WORTH_TELLING as i64;
    let mut out = Vec::new();
    let mut stack = vec![""];
    while let Some(at) = stack.pop() {
        let Some((path, amount)) = all.of.get(at) else {
            continue;
        };
        let parts: Vec<(&String, i64)> = all.inside.get(at).map_or_else(Vec::new, |list| {
            let amounts = list.iter().map(|c| (c, all.of[c].1));
            amounts.filter(|c| c.1.abs() >= least).collect()
        });
        let most = parts.iter().map(|c| c.1.abs()).max().unwrap_or(0);
        let one_way = parts.iter().all(|c| (c.1 > 0) == (*amount > 0));
        // Many small parts of one thing read better as that one thing.
        let whole = one_way && most * 100 < amount.abs() * 45;
        let holds_strangers = at.is_empty() || is_shelf(&full(root, path), p);
        if parts.is_empty() || (whole && !holds_strangers) {
            if amount.abs() >= least {
                out.push(Picked {
                    path: path.clone(),
                    amount: *amount,
                    loose: false,
                });
            }
            continue;
        }
        let rest = amount - parts.iter().map(|c| c.1).sum::<i64>();
        if rest.abs() >= least {
            out.push(Picked {
                path: path.clone(),
                amount: rest,
                loose: true,
            });
        }
        stack.extend(parts.iter().map(|c| c.0.as_str()));
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.amount.unsigned_abs()));
    out
}

/// A folder's path below the root, such as `\Users\me`, or nothing for the root.
fn below(tree: &Tree, mut id: DirId) -> String {
    let mut names = Vec::new();
    while tree.dirs[id as usize].parent != NO_PARENT {
        names.push(tree.name_text(tree.dirs[id as usize].name));
        id = tree.dirs[id as usize].parent;
    }
    names.iter().rev().flat_map(|n| ["\\", n]).collect()
}

fn full(root: &str, path: &str) -> String {
    match path.strip_prefix('\\') {
        Some(inner) => join(root, inner),
        None => root.to_string(),
    }
}
