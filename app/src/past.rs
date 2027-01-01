//! The graph on the What changed page: how much was in use over time, and how
//! much appeared in each stretch of it.

use crate::facts::{facts, scans};
use crate::store::Store;
use crate::view::file_time;
use serde::Serialize;
use std::collections::HashMap;

#[derive(Serialize)]
pub struct PastView {
    root: String,
    /// When DiskLens first noted anything about this drive.
    began: i64,
    /// Seconds since 1970 and bytes in use, oldest first. The first may lie
    /// before the time asked for, so that the line starts at the edge.
    used: Vec<(i64, u64)>,
    /// What appeared in each stretch of time and is still there. Empty if the
    /// drive has no scan that noted when files appeared.
    added: Vec<Added>,
}

#[derive(Serialize, Clone, Default)]
pub struct Added {
    bytes: u64,
    /// The apps or folders that most of it belongs to.
    top: Vec<(String, u64)>,
}

/// `edges` are the moments between the stretches, oldest first. The window
/// picks them, because it knows the local time zone.
pub fn past(store: &Store, edges: &[i64]) -> Vec<PastView> {
    let (Some(&from), Some(&to)) = (edges.first(), edges.last()) else {
        return Vec::new();
    };
    let history = store.history();
    let facts = facts(store);
    let scans = scans(store);
    let ends: Vec<i64> = edges.iter().map(|&e| file_time(e)).collect();
    store
        .connected()
        .into_iter()
        .filter_map(|(v, _)| {
            let all = history.as_ref().and_then(|h| h.used(&v.id).ok());
            let all = all.unwrap_or_default();
            let first = all.partition_point(|u| u.0 < from).saturating_sub(1);
            let used = all[first..].iter().copied().filter(|u| u.0 <= to);
            let used: Vec<_> = used.collect();
            let scan = scans.iter().find(|s| s.0 == v.root).map(|s| &s.1.tree);
            let dated = scan.filter(|t| t.files.iter().any(|f| f.created != 0));
            let mut added = Vec::new();
            if let Some(tree) = dated {
                let owners = facts.owners(&v.root, tree);
                let mut sums = vec![Added::default(); edges.len() - 1];
                let mut by: Vec<HashMap<String, u64>> = vec![HashMap::new(); sums.len()];
                for f in &tree.files {
                    let at = ends.partition_point(|&e| e <= f.created);
                    if at == 0 || at == ends.len() {
                        continue;
                    }
                    sums[at - 1].bytes += f.bytes;
                    let whose = match owners[f.parent as usize] {
                        Some(n) => facts.apps[n as usize].name.clone(),
                        None => match f.parent {
                            0 => tree.name_text(f.name),
                            dir => match tree.name_text(tree.dirs[dir as usize].name) {
                                // The bin keeps a folder for each account.
                                n if n.starts_with("S-1-5-") => "Recycle Bin".into(),
                                n => n,
                            },
                        },
                    };
                    *by[at - 1].entry(whose).or_default() += f.bytes;
                }
                for (sum, by) in sums.iter_mut().zip(by) {
                    sum.top = by.into_iter().collect();
                    sum.top
                        .sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                    sum.top.truncate(3);
                }
                added = sums;
            }
            (!all.is_empty() || !added.is_empty()).then(|| PastView {
                root: v.root,
                began: all.first().map_or(0, |u| u.0),
                used,
                added,
            })
        })
        .collect()
}
