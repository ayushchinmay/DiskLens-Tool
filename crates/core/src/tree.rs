//! The in-memory picture of a scanned drive: every folder, plus each file big
//! enough to matter. Smaller files are summed into their folder, which keeps
//! millions of files cheap to hold; the app lists a folder live when opened.

use crate::journal::Trail;

pub type DirId = u32;
pub const NO_PARENT: DirId = u32::MAX;

/// Windows would not let us look inside.
pub const NO_ACCESS: u8 = 1;
/// A junction, symlink or mounted volume: shown, never entered.
pub const LINK: u8 = 2;
/// On the top folder: the scan saw every folder there is, so whatever can't be
/// opened now keeps the size it had then.
pub const WHOLE: u8 = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Name {
    pub(crate) start: u32,
    pub(crate) len: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dir {
    pub name: Name,
    pub parent: DirId,
    pub flags: u8,
    /// Identifies the folder in Windows' change log.
    pub file_id: u64,
    /// Files directly inside this folder.
    pub own_bytes: u64,
    pub own_files: u32,
    /// Listed here but already counted at another name for the same file.
    pub shared_bytes: u64,
    /// Space lost to rounding, because a drive gives each file whole blocks.
    pub own_waste: u64,
    pub total_waste: u64,
    /// This folder and everything below it.
    pub total_bytes: u64,
    pub total_files: u64,
    /// Most recent change to any file below, in Windows file time.
    pub newest: i64,
    /// The same for files directly inside this folder.
    pub own_newest: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigFile {
    /// Windows' ID for the file, or 0 from an older saved scan.
    pub id: u64,
    pub name: Name,
    pub parent: DirId,
    pub bytes: u64,
    pub modified: i64,
    /// When it appeared on this drive, or 0 if an older scan did not note it.
    pub created: i64,
}

/// Files with several names. Each counts in one folder only, and a refresh may
/// have to pick another, so this remembers all of them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Linked {
    /// File ID, folder and size, once for every name.
    pub names: Vec<(u64, DirId, u64)>,
    /// Big files left out of [`Tree::files`] because another name counts.
    pub files: Vec<BigFile>,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    /// What was scanned, such as `C:\`.
    pub root: Vec<u16>,
    /// Folder 0 is the root. A parent always comes before its children.
    pub dirs: Vec<Dir>,
    pub files: Vec<BigFile>,
    /// Where a refresh can pick up from. Taken out by whoever keeps it going.
    pub trail: Option<Trail>,
    pub(crate) names: Vec<u16>,
    pub(crate) linked: Linked,
    dir_start: Vec<u32>,
    dir_list: Vec<DirId>,
    file_start: Vec<u32>,
    file_list: Vec<u32>,
}

impl Tree {
    pub(crate) fn new(
        root: Vec<u16>,
        dirs: Vec<Dir>,
        files: Vec<BigFile>,
        names: Vec<u16>,
        linked: Linked,
    ) -> Self {
        let mut t = Tree {
            root,
            dirs,
            files,
            names,
            linked,
            ..Default::default()
        };
        t.add_up();
        t.build_children();
        t
    }

    fn add_up(&mut self) {
        for d in &mut self.dirs {
            d.total_bytes = d.own_bytes;
            // Noted for every name of a file, though it counts at only one.
            d.total_waste = d.own_waste.min(d.own_bytes);
            d.total_files = d.own_files as u64;
            d.newest = d.own_newest;
        }
        // Children come after parents, so one backwards pass adds everything.
        for i in (1..self.dirs.len()).rev() {
            let (bytes, waste, files, newest, parent) = {
                let d = &self.dirs[i];
                (
                    d.total_bytes,
                    d.total_waste,
                    d.total_files,
                    d.newest,
                    d.parent as usize,
                )
            };
            let p = &mut self.dirs[parent];
            p.total_bytes += bytes;
            p.total_waste += waste;
            p.total_files += files;
            p.newest = p.newest.max(newest);
        }
    }

    fn build_children(&mut self) {
        let n = self.dirs.len();
        let dirs = &self.dirs;
        (self.dir_start, self.dir_list) = group(n, dirs.iter().skip(1).map(|d| d.parent), 1, |i| {
            dirs[i as usize].total_bytes
        });
        let files = &self.files;
        (self.file_start, self.file_list) = group(n, files.iter().map(|f| f.parent), 0, |i| {
            files[i as usize].bytes
        });
    }

    /// Folders inside `id`, biggest first.
    pub fn child_dirs(&self, id: DirId) -> &[DirId] {
        let i = id as usize;
        &self.dir_list[self.dir_start[i] as usize..self.dir_start[i + 1] as usize]
    }

    /// Big files directly inside `id`, biggest first.
    pub fn child_files(&self, id: DirId) -> &[u32] {
        let i = id as usize;
        &self.file_list[self.file_start[i] as usize..self.file_start[i + 1] as usize]
    }

    pub fn name(&self, n: Name) -> &[u16] {
        &self.names[n.start as usize..n.start as usize + n.len as usize]
    }

    pub fn name_text(&self, n: Name) -> String {
        String::from_utf16_lossy(self.name(n))
    }

    /// Full path of a folder, in the exact characters Windows uses.
    pub fn path(&self, id: DirId) -> Vec<u16> {
        let mut chain = Vec::new();
        let mut at = id;
        while at != 0 {
            chain.push(at);
            at = self.dirs[at as usize].parent;
        }
        let mut p = self.root.clone();
        for d in chain.into_iter().rev() {
            p = crate::win::join(&p, self.name(self.dirs[d as usize].name));
        }
        p
    }

    pub fn path_text(&self, id: DirId) -> String {
        String::from_utf16_lossy(&self.path(id))
    }

    /// Finds a folder by its path below the root. An exact match wins, because
    /// some folders can hold both `Build` and `build`.
    pub fn find(&self, parts: &[&str]) -> Option<DirId> {
        parts.iter().try_fold(0, |at, part| {
            let named = |same: fn(&str, &str) -> bool| {
                self.child_dirs(at)
                    .iter()
                    .copied()
                    .find(|&c| same(&self.name_text(self.dirs[c as usize].name), part))
            };
            named(|a, b| a == b).or_else(|| named(|a, b| a.to_lowercase() == b.to_lowercase()))
        })
    }

    /// Places a scan of one folder where it belongs on its drive, so a part of
    /// a drive can stand in for the whole. `full` is the folder's path.
    pub fn hang_below(mut self, root: &str, full: &str) -> Tree {
        let steps: Vec<Vec<u16>> = full[root.len()..]
            .split('\\')
            .filter(|s| !s.is_empty())
            .map(|s| s.encode_utf16().collect())
            .collect();
        let shift = steps.len() as u32;
        let mut dirs = vec![Dir {
            parent: NO_PARENT,
            ..Dir::default()
        }];
        for (i, step) in steps.iter().enumerate() {
            let name = Name {
                start: self.names.len() as u32,
                len: step.len() as u16,
            };
            self.names.extend_from_slice(step);
            dirs.push(Dir {
                name,
                parent: i as u32,
                ..Dir::default()
            });
        }
        let top = self.dirs.remove(0);
        let last = dirs.last_mut().unwrap();
        *last = Dir {
            name: last.name,
            parent: last.parent,
            ..top
        };
        dirs.extend(self.dirs.into_iter().map(|d| Dir {
            parent: d.parent + shift,
            ..d
        }));
        for f in self.files.iter_mut().chain(&mut self.linked.files) {
            f.parent += shift;
        }
        for n in &mut self.linked.names {
            n.1 += shift;
        }
        let root = root.encode_utf16().collect();
        Tree::new(root, dirs, self.files, self.names, self.linked)
    }

    /// Folders from `id` down, including `id` itself.
    pub fn below(&self, id: DirId) -> impl Iterator<Item = DirId> + '_ {
        let mut stack = vec![id];
        std::iter::from_fn(move || {
            let at = stack.pop()?;
            stack.extend_from_slice(self.child_dirs(at));
            Some(at)
        })
    }

    /// Every file with several names: which folder it counts in, its size, and
    /// one entry for each name with the folder that name is in.
    #[allow(clippy::type_complexity)]
    pub(crate) fn links(
        &self,
    ) -> impl Iterator<Item = (impl Fn() -> DirId + '_, u64, &[(u64, DirId, u64)])> + '_ {
        let all = self.linked.names.chunk_by(|a, b| a.0 == b.0);
        all.filter(|same| same.len() > 1).map(|same| {
            let owner = || crate::scan::counts_in(&self.dirs, &self.names, same);
            (owner, same[0].2, same)
        })
    }

    /// Takes folders out of the totals after they have been removed from disk.
    pub fn forget(&mut self, ids: &[DirId]) {
        let mut gone = std::collections::HashSet::new();
        for &id in ids.iter().filter(|&&id| id != 0) {
            let d = &self.dirs[id as usize];
            let (bytes, waste, files) = (d.total_bytes, d.total_waste, d.total_files);
            let below: Vec<DirId> = self.below(id).collect();
            for &d in &below {
                let d = &mut self.dirs[d as usize];
                (d.own_bytes, d.own_waste, d.own_files, d.shared_bytes) = (0, 0, 0, 0);
                (d.total_bytes, d.total_waste, d.total_files) = (0, 0, 0);
                // If a refresh meets it again, in the bin say, it starts afresh.
                d.file_id = 0;
            }
            self.change(self.dirs[id as usize].parent, |d| {
                d.total_bytes = d.total_bytes.saturating_sub(bytes);
                d.total_waste = d.total_waste.saturating_sub(waste);
                d.total_files = d.total_files.saturating_sub(files);
            });
            gone.extend(below);
        }
        self.files.retain(|f| !gone.contains(&f.parent));
        self.linked.files.retain(|f| !gone.contains(&f.parent));
        self.linked.names.retain(|n| !gone.contains(&n.1));
        self.build_children();
    }

    /// The same for files directly inside one folder, by name and size.
    pub fn forget_files(&mut self, folder: DirId, gone: &[(String, u64)]) {
        let gone = gone
            .iter()
            .map(|(name, bytes)| (folder, name.clone(), *bytes));
        self.forget_loose(&gone.collect::<Vec<_>>());
    }

    /// The same for files in many folders, each with its folder.
    pub fn forget_loose(&mut self, gone: &[(DirId, String, u64)]) {
        use std::collections::HashSet;
        let folders: HashSet<DirId> = gone.iter().map(|g| g.0).collect();
        let which: HashSet<(DirId, &str)> = gone.iter().map(|g| (g.0, g.1.as_str())).collect();
        let all = &self.names;
        self.files.retain(|f| {
            let name = &all[f.name.start as usize..f.name.start as usize + f.name.len as usize];
            !folders.contains(&f.parent)
                || !which.contains(&(f.parent, String::from_utf16_lossy(name).as_str()))
        });
        for &(folder, _, bytes) in gone {
            let d = &mut self.dirs[folder as usize];
            d.own_bytes = d.own_bytes.saturating_sub(bytes);
            d.own_files = d.own_files.saturating_sub(1);
            self.change(folder, |d| {
                d.total_bytes = d.total_bytes.saturating_sub(bytes);
                d.total_waste = d.total_waste.min(d.total_bytes);
                d.total_files = d.total_files.saturating_sub(1);
            });
        }
        self.build_children();
    }

    /// Adds space that moved into a folder, such as the Recycle Bin. Returns
    /// the folder's ID: it belongs in the trail's folders, so that the next
    /// refresh counts what is really there instead.
    #[must_use]
    pub fn credit(&mut self, folder: DirId, bytes: u64) -> u64 {
        self.dirs[folder as usize].own_bytes += bytes;
        self.change(folder, |d| d.total_bytes += bytes);
        self.build_children();
        self.dirs[folder as usize].file_id
    }

    /// Applies a change to a folder and everything above it.
    fn change(&mut self, from: DirId, f: impl Fn(&mut Dir)) {
        let mut at = from;
        while at != NO_PARENT {
            f(&mut self.dirs[at as usize]);
            at = self.dirs[at as usize].parent;
        }
    }

    pub fn unreadable(&self) -> usize {
        self.dirs
            .iter()
            .filter(|d| d.flags & NO_ACCESS != 0)
            .count()
    }
}

/// Groups items by parent and sorts each group by size, biggest first.
fn group(
    parents: usize,
    items: impl Iterator<Item = DirId> + Clone,
    first_id: u32,
    size: impl Fn(u32) -> u64,
) -> (Vec<u32>, Vec<u32>) {
    let mut start = vec![0u32; parents + 1];
    let mut count = 0usize;
    for p in items.clone() {
        start[p as usize + 1] += 1;
        count += 1;
    }
    for i in 0..parents {
        start[i + 1] += start[i];
    }
    let mut next = start.clone();
    let mut list = vec![0u32; count];
    for (i, p) in items.enumerate() {
        let slot = &mut next[p as usize];
        list[*slot as usize] = i as u32 + first_id;
        *slot += 1;
    }
    for w in start.windows(2) {
        list[w[0] as usize..w[1] as usize].sort_by_key(|&i| std::cmp::Reverse(size(i)));
    }
    (start, list)
}
