//! The Files view: the biggest files, and what types of file use the space.

use crate::facts::{facts, scans, Who};
use crate::store::Store;
use crate::view::unix;
use disklens_core::clean::path_now;
use disklens_core::kinds::{ending, kind, Pattern, KINDS, OTHER};
use disklens_core::Tree;
use serde::Serialize;
use std::collections::HashMap;

const ROWS: usize = 300;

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
