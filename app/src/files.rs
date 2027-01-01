//! The Files view: the biggest files, what types of file use the space, and
//! files that look like copies of each other.

use crate::facts::{facts, scans, Facts, Who};
use crate::store::Store;
use crate::view::unix;
use disklens_core::clean::path_now;
use disklens_core::kinds::{ending, kind, Pattern, KINDS, OTHER};
use disklens_core::places::within;
use disklens_core::Tree;
use serde::Serialize;
use std::collections::HashMap;

const ROWS: usize = 300;
/// Most sets of copies to list.
const SETS: usize = 100;
/// Smaller copies are not worth anyone's time.
const WORTH_A_LOOK: u64 = 10 << 20;

#[derive(Serialize)]
pub struct FilesView {
    /// Every type, in a fixed order, with its biggest endings.
    kinds: Vec<KindView>,
    /// Files under 1 MB on these drives. A scan does not note their names.
    small: u64,
    /// The biggest files that fit, and how many more there are.
    rows: Vec<FileRow>,
    count: usize,
    bytes: u64,
}

#[derive(Serialize)]
pub struct KindView {
    name: &'static str,
    bytes: u64,
    count: usize,
    ends: Vec<(String, u64, usize)>,
}

#[derive(Serialize)]
pub struct FileRow {
    path: String,
    bytes: u64,
    modified: i64,
    kind: &'static str,
    app: Option<Who>,
}

/// `root` empty means every drive, and `only` empty every type. `only` can also
/// be one ending, such as `.mp4`.
pub fn files(store: &Store, root: &str, text: &str, only: &str) -> FilesView {
    let facts = facts(store);
    let want = Pattern::new(text);
    let scans = scans(store);
    let scans: Vec<_> = scans
        .iter()
        .filter(|s| root.is_empty() || s.0 == root)
        .collect();
    let mut ends: HashMap<String, (&'static str, u64, usize)> = HashMap::new();
    let mut hits: Vec<(u64, usize, usize)> = Vec::new();
    let (mut all, mut big, mut bytes) = (0, 0, 0);
    for (n, (_, s)) in scans.iter().enumerate() {
        all += s.tree.dirs[0].total_bytes;
        for (i, f) in s.tree.files.iter().enumerate() {
            big += f.bytes;
            let name = s.tree.name_text(f.name);
            if !want.fits(&name) {
                continue;
            }
            let end = ending(&name);
            let fits = match only.strip_prefix('.') {
                Some(one) => one == end,
                None => only.is_empty(),
            };
            let of = ends.entry(end).or_insert_with_key(|e| (kind(e), 0, 0));
            of.1 += f.bytes;
            of.2 += 1;
            if fits || of.0 == only {
                hits.push((f.bytes, n, i));
                bytes += f.bytes;
            }
        }
    }
    let count = hits.len();
    hits.sort_unstable_by_key(|h| std::cmp::Reverse(h.0));
    hits.truncate(ROWS);
    let rows = hits
        .into_iter()
        .map(|(bytes, n, i)| {
            let (root, s) = scans[n];
            let path = full_path(&s.tree, root, i);
            FileRow {
                app: facts.who(&path),
                kind: kind(&ending(&path)),
                modified: unix(s.tree.files[i].modified),
                path,
                bytes,
            }
        })
        .collect();
    let kinds = KINDS.iter().map(|k| k.0).chain([OTHER]);
    let kinds = kinds
        .map(|name| {
            let mine = ends.iter().filter(|e| e.1 .0 == name);
            let mut ends: Vec<_> = mine.map(|(e, n)| (e.clone(), n.1, n.2)).collect();
            ends.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let (bytes, count) = ends.iter().fold((0, 0), |n, e| (n.0 + e.1, n.1 + e.2));
            ends.truncate(8);
            KindView {
                name,
                bytes,
                count,
                ends,
            }
        })
        .collect();
    FilesView {
        kinds,
        small: all.saturating_sub(big),
        rows,
        count,
        bytes,
    }
}

fn full_path(tree: &Tree, root: &str, file: usize) -> String {
    let f = &tree.files[file];
    let up = path_now(tree, f.parent, root);
    format!("{}\\{}", up.trim_end_matches('\\'), tree.name_text(f.name))
}

/// Files with the same name and size.
#[derive(Serialize)]
pub struct Copies {
    name: String,
    /// Size of one of them.
    bytes: u64,
    places: Vec<CopyView>,
}

#[derive(Serialize)]
pub struct CopyView {
    path: String,
    modified: i64,
    app: Option<Who>,
}

#[derive(Serialize)]
pub struct CopiesView {
    sets: Vec<Copies>,
    count: usize,
    /// What all but one of each set use.
    extra: u64,
}

/// Leaves out Windows and installed programs, which need their own copies.
pub fn copies(store: &Store, root: &str) -> CopiesView {
    let facts = facts(store);
    let scans = scans(store);
    let mut same: HashMap<(String, u64), Vec<(usize, usize)>> = HashMap::new();
    for (n, (_, s)) in scans.iter().enumerate() {
        let skip = programs(&facts, &scans[n].0, &s.tree);
        for (i, f) in s.tree.files.iter().enumerate() {
            if f.bytes >= WORTH_A_LOOK && !skip[f.parent as usize] {
                let name = s.tree.name_text(f.name).to_lowercase();
                same.entry((name, f.bytes)).or_default().push((n, i));
            }
        }
    }
    let on = |n: usize| root.is_empty() || scans[n].0 == root;
    let mut sets: Vec<_> = same
        .into_iter()
        .filter(|(_, at)| at.len() > 1 && at.iter().any(|a| on(a.0)))
        .collect();
    let extra = |bytes: u64, at: &[(usize, usize)]| bytes * (at.len() as u64 - 1);
    sets.sort_by(|a, b| {
        let of = |s: &((String, u64), Vec<_>)| extra(s.0 .1, &s.1);
        of(b).cmp(&of(a)).then_with(|| a.0.cmp(&b.0))
    });
    let (count, total) = (sets.len(), sets.iter().map(|s| extra(s.0 .1, &s.1)).sum());
    sets.truncate(SETS);
    let sets = sets
        .into_iter()
        .map(|((_, bytes), at)| {
            let (n, i) = at[0];
            let t = &scans[n].1.tree;
            let places = at.into_iter().map(|(n, i)| {
                let (root, s) = &scans[n];
                let path = full_path(&s.tree, root, i);
                CopyView {
                    app: facts.who(&path),
                    modified: unix(s.tree.files[i].modified),
                    path,
                }
            });
            Copies {
                name: t.name_text(t.files[i].name),
                bytes,
                places: places.collect(),
            }
        })
        .collect();
    CopiesView {
        sets,
        count,
        extra: total,
    }
}

/// Marks every folder that belongs to Windows, to an installed program or to
/// the Recycle Bin.
fn programs(facts: &Facts, root: &str, tree: &Tree) -> Vec<bool> {
    let p = &facts.places;
    let mut skip: Vec<bool> = Vec::with_capacity(tree.dirs.len());
    for (id, d) in tree.dirs.iter().enumerate() {
        let above = skip.get(d.parent as usize).copied().unwrap_or(false);
        // These all sit at the top of a drive.
        let here = d.parent == 0 && {
            let path = path_now(tree, id as u32, root);
            let low = path.to_lowercase();
            within(&path, &p.windows)
                || within(&path, &p.program_data)
                || p.programs.iter().any(|b| within(&path, b))
                || low.ends_with(":\\$recycle.bin")
        };
        skip.push(above || here);
    }
    skip
}
