//! Turns scans into the small, ready-to-draw answers the window asks for.

use crate::facts::{facts, scans, word, Facts, Who};
use crate::settings::is_left_out;
use crate::store::{now, Scanned, Store, Work};
use disklens_core::age::{ages, group, latest, Ages};
use disklens_core::apps::{self, How, Role};
use disklens_core::changes;
use disklens_core::clean::{self, lookup, Group, Safety};
use disklens_core::explain::{explain, tip, Kind, WORTH_SHOWING};
use disklens_core::kinds::Pattern;
use disklens_core::places::{within, Places};
use disklens_core::recycle;
use disklens_core::tree::{BigFile, DirId, LINK, NO_ACCESS};
use disklens_core::{list_folder, volume, Tree};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::sync::atomic::Ordering::Relaxed;

/// Rows sent to the window at once. The rest are summed into one line.
const MAX_ROWS: usize = 500;
/// The map draws folders inside folders, down to this share of what it shows.
/// Smaller ones would be a few dots on the screen.
const SPECK: u64 = 6000;
/// And never deeper than this.
const DEEPEST: u32 = 12;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriveView {
    root: String,
    label: String,
    file_system: String,
    total: u64,
    free: u64,
    /// `idle`, `loading`, `waiting`, `scanning` or `refreshing`
    work: &'static str,
    /// Share of the used space seen so far, 0 to 1.
    progress: f64,
    files_seen: u64,
    scanned_at: Option<i64>,
    /// A refresh needs to read only what changed.
    quick: bool,
    counted: u64,
    unreadable: usize,
    problem: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    name: String,
    path: String,
    /// `drive`, `folder`, `file` or `link`
    kind: &'static str,
    /// `None` when it appeared after the scan, so its size isn't known.
    bytes: Option<u64>,
    files: u64,
    /// Seconds since 1970, or 0 when unknown.
    modified: i64,
    #[serde(flatten)]
    age: Age,
    blocked: bool,
    /// The user chose not to count it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    left_out: bool,
    /// What is big enough inside to draw within its block, biggest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    inside: Vec<Inner>,
}

/// Something inside an [`Item`]. Its path follows from where it is.
#[derive(Serialize, Clone)]
pub struct Inner {
    name: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    file: bool,
    bytes: u64,
    files: u64,
    #[serde(flatten)]
    age: Age,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    inside: Vec<Inner>,
}

/// How long ago something was added or changed.
#[derive(Serialize, Clone, Copy, Default)]
pub struct Age {
    /// As in [`disklens_core::age::group`]. For a folder, where most of it is.
    age: u8,
    /// A file's own time, in seconds since 1970.
    #[serde(skip_serializing_if = "is_zero")]
    since: i64,
    /// How much of a folder is from the past week.
    #[serde(skip_serializing_if = "is_zero")]
    week: i64,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

impl Age {
    fn file(created: i64, modified: i64, now: i64) -> Self {
        let at = latest(created, modified, now);
        Age {
            age: group(at, now),
            since: unix(at),
            week: 0,
        }
    }
}

/// The ages of a whole scan, as of now.
struct Aged {
    now: i64,
    dirs: Vec<Ages>,
}

impl Aged {
    fn of(t: &Tree) -> Self {
        let now = file_time(now());
        Aged {
            now,
            dirs: ages(t, now),
        }
    }

    fn dir(&self, id: DirId) -> Age {
        let a = &self.dirs[id as usize];
        Age {
            age: a.most(),
            since: 0,
            week: a.week() as i64,
        }
    }

    fn file(&self, f: &BigFile) -> Age {
        Age::file(f.created, f.modified, self.now)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderView {
    path: String,
    bytes: u64,
    files: u64,
    items: Vec<Item>,
    more_count: usize,
    more_bytes: u64,
    /// Listed here but counted in another folder.
    shared: u64,
    /// On a drive's top level: used space the scan could not see.
    unseen: u64,
    /// On a drive's top level: what the user chose to leave out.
    left_out: u64,
    /// Windows refused to list this folder just now.
    blocked: bool,
}

#[derive(Serialize)]
pub struct Found {
    items: Vec<Item>,
    /// All matches, including those beyond the rows sent.
    count: usize,
}

pub fn drives(store: &Store) -> Vec<DriveView> {
    store
        .connected()
        .into_iter()
        .map(|(v, d)| {
            let (work, p) = match &d.work {
                Work::Idle => ("idle", None),
                Work::Loading => ("loading", None),
                Work::Waiting(_) => ("waiting", None),
                Work::Scanning(p) => ("scanning", Some(p)),
                Work::Refreshing(_) => ("refreshing", None),
            };
            let seen = p.map_or(0, |p| p.bytes.load(Relaxed));
            let s = d.scanned.as_deref();
            DriveView {
                progress: (seen as f64 / v.used().max(1) as f64).min(0.99),
                files_seen: p.map_or(0, |p| p.files.load(Relaxed)),
                work,
                scanned_at: s.map(|s| s.info.scanned_at),
                quick: d.trail.is_some(),
                counted: s.map_or(0, |s| s.tree.dirs[0].total_bytes),
                unreadable: s.map_or(0, |s| s.tree.unreadable()),
                problem: d.problem,
                label: label(&v),
                root: v.root,
                file_system: v.file_system,
                total: v.total,
                free: v.free,
            }
        })
        .collect()
}

/// File Explorer's name for a drive nobody has named.
fn label(v: &disklens_core::Volume) -> String {
    if v.label.is_empty() {
        "Local Disk".into()
    } else {
        v.label.clone()
    }
}

/// A folder's contents, biggest first. An empty path means all drives.
pub fn folder(store: &Store, path: &str) -> Result<FolderView, String> {
    if path.is_empty() {
        return Ok(all_drives(store));
    }
    let root = format!("{}\\", path.get(..2).ok_or("That is not a folder path.")?);
    let vol = volume::volume(&root).ok_or("That drive is not connected.")?;
    let scanned = store
        .drive(&vol.id)
        .scanned
        .ok_or("This drive has not been scanned yet.")?;
    let tree = &scanned.tree;
    let parts: Vec<&str> = path[2..].split('\\').filter(|p| !p.is_empty()).collect();
    let id = tree
        .find(&parts)
        .ok_or("That folder was not there at the last scan.")?;
    let dir = &tree.dirs[id as usize];
    let here = on_drive(tree, id, &root);

    // Ask Windows for the current contents, so small files show up too and
    // things deleted since the scan do not.
    let live = list_folder(&here);
    let blocked = live.is_err();
    let aged = Aged::of(tree);
    let mut items = Vec::new();
    match live {
        Ok(entries) => {
            let known: HashMap<String, DirId> = tree
                .child_dirs(id)
                .iter()
                .map(|&c| (tree.name_text(tree.dirs[c as usize].name), c))
                .collect();
            let base = String::from_utf16_lossy(&here);
            for e in entries {
                match known.get(&e.name) {
                    Some(&c) if e.is_dir => items.push(folder_item(tree, c, &base, &aged)),
                    _ => items.push(Item {
                        path: join(&base, &e.name),
                        name: e.name,
                        kind: if e.is_link {
                            "link"
                        } else if e.is_dir {
                            "folder"
                        } else {
                            "file"
                        },
                        bytes: (!e.is_dir || e.is_link).then_some(e.bytes),
                        files: 0,
                        modified: unix(e.modified),
                        age: Age::file(e.created, e.modified, aged.now),
                        blocked: false,
                        left_out: false,
                        inside: Vec::new(),
                    }),
                }
            }
        }
        Err(_) => {
            let base = String::from_utf16_lossy(&here);
            items.extend(
                tree.child_dirs(id)
                    .iter()
                    .map(|&c| folder_item(tree, c, &base, &aged)),
            );
            // An administrator's scan may have seen big files in here.
            items.extend(tree.child_files(id).iter().map(|&f| {
                let f = &tree.files[f as usize];
                let name = tree.name_text(f.name);
                Item {
                    path: join(&base, &name),
                    name,
                    kind: "file",
                    bytes: Some(f.bytes),
                    files: 0,
                    modified: unix(f.modified),
                    age: aged.file(f),
                    blocked: false,
                    left_out: false,
                    inside: Vec::new(),
                }
            }));
        }
    }
    let left_out = store.left_out();
    for it in items.iter_mut().filter(|i| is_left_out(&left_out, &i.path)) {
        (it.left_out, it.bytes, it.files) = (true, Some(0), 0);
    }
    items.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    let rest = items.split_off(items.len().min(MAX_ROWS));
    let least = dir.total_bytes / SPECK;
    let inner = tree.child_dirs(id).iter().copied();
    let big: HashMap<String, DirId> = inner
        .take_while(|&c| tree.dirs[c as usize].total_bytes > least)
        .map(|c| (tree.name_text(tree.dirs[c as usize].name), c))
        .collect();
    for it in items.iter_mut().filter(|i| i.kind == "folder") {
        if let Some(&c) = big.get(&it.name) {
            it.inside = nest(tree, c, least, DEEPEST, &aged);
        }
    }
    Ok(FolderView {
        path: String::from_utf16_lossy(&here),
        bytes: dir.total_bytes,
        files: dir.total_files,
        items,
        more_count: rest.len(),
        more_bytes: rest.iter().filter_map(|i| i.bytes).sum(),
        shared: dir.shared_bytes,
        unseen: if id == 0 {
            let known = dir.total_bytes + scanned.left_out;
            scanned.info.used.saturating_sub(known)
        } else {
            0
        },
        left_out: if id == 0 { scanned.left_out } else { 0 },
        blocked,
    })
}

fn all_drives(store: &Store) -> FolderView {
    let drives = store.connected();
    let least = drives.iter().map(|(v, _)| v.used()).sum::<u64>() / SPECK;
    let mut items: Vec<Item> = drives
        .into_iter()
        .map(|(v, d)| {
            let s: Option<&Scanned> = d.scanned.as_deref();
            let aged = s.map(|s| (s, Aged::of(&s.tree)));
            Item {
                name: format!("{} {}", &v.root[..2], label(&v)),
                kind: "drive",
                bytes: Some(v.used()),
                files: s.map_or(0, |s| s.tree.dirs[0].total_files),
                modified: 0,
                age: aged.as_ref().map_or_else(Age::default, |a| a.1.dir(0)),
                blocked: false,
                left_out: false,
                inside: aged.map_or_else(Vec::new, |(s, aged)| {
                    nest(&s.tree, 0, least, DEEPEST, &aged)
                }),
                path: v.root,
            }
        })
        .collect();
    items.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    FolderView {
        path: String::new(),
        bytes: items.iter().filter_map(|i| i.bytes).sum(),
        files: items.iter().map(|i| i.files).sum(),
        items,
        more_count: 0,
        more_bytes: 0,
        shared: 0,
        unseen: 0,
        left_out: 0,
        blocked: false,
    }
}

/// Top folders so far, while a first scan is still running.
pub fn live(store: &Store, root: &str) -> Vec<Item> {
    let Some(v) = volume::volume(root) else {
        return Vec::new();
    };
    let Work::Scanning(p) = store.drive(&v.id).work else {
        return Vec::new();
    };
    let mut items: Vec<Item> = p
        .top
        .get()
        .into_iter()
        .flatten()
        .map(|(name, bytes)| Item {
            path: join(root, name),
            name: name.clone(),
            kind: "folder",
            bytes: Some(bytes.load(Relaxed)),
            files: 0,
            modified: 0,
            age: Age::default(),
            blocked: false,
            left_out: false,
            inside: Vec::new(),
        })
        .collect();
    items.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    items.truncate(MAX_ROWS);
    items
}

/// Folders, and files of 1 MB or more, whose name contains `text`, on every
/// scanned drive, biggest first.
pub fn search(store: &Store, text: &str) -> Found {
    const ROWS: usize = 200;
    let want = Pattern::new(text);
    if want.is_empty() {
        return Found {
            items: Vec::new(),
            count: 0,
        };
    }
    let mut hits: Vec<(u64, usize, bool, u32)> = Vec::new();
    let scans = scans(store);
    for (n, (_, s)) in scans.iter().enumerate() {
        let t = &s.tree;
        let matches = |name| want.fits(&t.name_text(name));
        for (i, d) in t
            .dirs
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, d)| (s.left_out == 0 || d.total_bytes > 0) && matches(d.name))
        {
            hits.push((d.total_bytes, n, true, i as u32));
        }
        for (i, f) in t.files.iter().enumerate().filter(|(_, f)| matches(f.name)) {
            hits.push((f.bytes, n, false, i as u32));
        }
    }
    let count = hits.len();
    hits.sort_unstable_by_key(|h| std::cmp::Reverse(h.0));
    hits.truncate(ROWS);
    let mut aged: HashMap<usize, Aged> = HashMap::new();
    let items = hits
        .into_iter()
        .map(|(bytes, n, is_dir, i)| {
            let (root, s) = &scans[n];
            let t = &s.tree;
            let aged = aged.entry(n).or_insert_with(|| Aged::of(t));
            let parent = if is_dir {
                t.dirs[i as usize].parent
            } else {
                t.files[i as usize].parent
            };
            let base = String::from_utf16_lossy(&on_drive(t, parent, root));
            if is_dir {
                return folder_item(t, i, &base, aged);
            }
            let f = &t.files[i as usize];
            let name = t.name_text(f.name);
            Item {
                path: join(&base, &name),
                name,
                kind: "file",
                bytes: Some(bytes),
                files: 0,
                modified: unix(f.modified),
                age: aged.file(f),
                blocked: false,
                left_out: false,
                inside: Vec::new(),
            }
        })
        .collect();
    Found { items, count }
}

fn folder_item(t: &Tree, id: DirId, base: &str, aged: &Aged) -> Item {
    let d = &t.dirs[id as usize];
    let name = t.name_text(d.name);
    Item {
        path: join(base, &name),
        name,
        kind: if d.flags & LINK != 0 {
            "link"
        } else {
            "folder"
        },
        bytes: Some(d.total_bytes),
        files: d.total_files,
        modified: unix(d.newest),
        age: aged.dir(id),
        blocked: d.flags & NO_ACCESS != 0,
        left_out: false,
        inside: Vec::new(),
    }
}

/// Everything in a folder of more than `least` bytes, folders within folders.
fn nest(t: &Tree, id: DirId, least: u64, deep: u32, aged: &Aged) -> Vec<Inner> {
    if deep == 0 {
        return Vec::new();
    }
    let dirs = t.child_dirs(id).iter().map(|&c| (c, &t.dirs[c as usize]));
    let dirs = dirs
        .take_while(|(_, d)| d.total_bytes > least)
        .map(|(c, d)| Inner {
            name: t.name_text(d.name),
            file: false,
            bytes: d.total_bytes,
            files: d.total_files,
            age: aged.dir(c),
            inside: nest(t, c, least, deep - 1, aged),
        });
    let files = t.child_files(id).iter().map(|&f| &t.files[f as usize]);
    let files = files.take_while(|f| f.bytes > least).map(|f| Inner {
        name: t.name_text(f.name),
        file: true,
        bytes: f.bytes,
        files: 0,
        age: aged.file(f),
        inside: Vec::new(),
    });
    let mut all: Vec<Inner> = dirs.chain(files).collect();
    all.sort_by_key(|i| std::cmp::Reverse(i.bytes));
    all
}

/// A folder's path using the letter its drive has now, not at scan time.
fn on_drive(t: &Tree, id: DirId, root: &str) -> Vec<u16> {
    let mut p = t.path(id);
    for (slot, c) in p.iter_mut().zip(root.encode_utf16()) {
        *slot = c;
    }
    p
}

fn join(base: &str, name: &str) -> String {
    format!("{}\\{name}", base.trim_end_matches('\\'))
}

pub fn file_time(unix: i64) -> i64 {
    unix.saturating_add(11_644_473_600)
        .saturating_mul(10_000_000)
}

/// Windows counts tenths of microseconds from 1601.
pub fn unix(file_time: i64) -> i64 {
    if file_time <= 0 {
        0
    } else {
        file_time / 10_000_000 - 11_644_473_600
    }
}

// ---- free up space ----

#[derive(Serialize)]
pub struct Peek {
    name: String,
    bytes: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceView {
    /// Names this list of offers when asking to clean.
    list: u64,
    offers: Vec<OfferView>,
    bins: Vec<BinView>,
    things: Vec<ThingView>,
    drives: Vec<Scope>,
    /// The drive Windows is on.
    system: String,
}

/// What one drive holds, or `None` if it has not been scanned.
#[derive(Serialize)]
pub struct Scope {
    root: String,
    bytes: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OfferView {
    /// Its place in the list the store remembers.
    id: usize,
    title: String,
    path: String,
    group: &'static str,
    safe: bool,
    why: String,
    close: &'static str,
    bytes: u64,
    idle_days: Option<i64>,
    /// Only an administrator can remove it, so it can't be picked.
    admin: bool,
    /// The app in `close` is running, so this has to wait.
    open: bool,
}

#[derive(Serialize)]
pub struct BinView {
    root: String,
    bytes: u64,
    items: u64,
    /// How many of them were cleared here and can be put back.
    undo: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThingView {
    name: String,
    path: String,
    is_file: bool,
    bytes: u64,
    kind: &'static str,
    what: String,
    advice: String,
    inside: Vec<Peek>,
    modified: i64,
}

pub fn space(store: &Store) -> SpaceView {
    let (list, offers) = store.offer();
    let mut running = BTreeMap::new();
    let offers = offers
        .into_iter()
        .enumerate()
        .map(|(id, (_, c))| OfferView {
            id,
            title: c.title,
            path: c.path,
            group: match c.group {
                Group::Temp => "temp",
                Group::Web => "web",
                Group::Games => "games",
                Group::Apps => "apps",
                Group::Downloads => "downloads",
                Group::Project => "project",
            },
            safe: c.safety == Safety::Safe,
            why: c.why,
            close: c.close,
            bytes: c.bytes,
            idle_days: c.idle_days,
            admin: c.admin,
            open: *running
                .entry(c.close)
                .or_insert_with(|| clean::is_open(c.close)),
        })
        .collect();
    let places = Places::of_this_pc();
    let (mut things, mut bins, mut drives) = (Vec::new(), Vec::new(), Vec::new());
    for (v, d) in store.connected() {
        if let Some((bytes, items)) = recycle::bin(&v.root).filter(|b| b.1 > 0) {
            bins.push(BinView {
                root: v.root.clone(),
                bytes,
                items,
                undo: store.undoable(&v.root, false),
            });
        }
        let Some(s) = d.scanned else {
            drives.push(Scope {
                root: v.root,
                bytes: None,
            });
            continue;
        };
        things.extend(explain(&s.tree, &v.root, &places));
        drives.push(Scope {
            root: v.root,
            bytes: Some(s.tree.dirs[0].total_bytes),
        });
    }
    things.sort_by_key(|t| std::cmp::Reverse(t.bytes));
    let things = things
        .into_iter()
        .map(|t| ThingView {
            name: t.name,
            path: t.path,
            is_file: t.is_file,
            bytes: t.bytes,
            kind: match t.kind {
                Kind::Windows => "Windows",
                Kind::Program => "Programs",
                Kind::Game => "Games",
                Kind::AppData => "App data",
                Kind::VirtualDisk => "Virtual disks",
                Kind::Media => "Photos, video, sound",
                Kind::Models => "AI models",
                Kind::Yours => "Your files",
            },
            what: t.what,
            advice: t.advice,
            inside: t
                .inside
                .into_iter()
                .map(|(name, bytes)| Peek { name, bytes })
                .collect(),
            modified: unix(t.newest),
        })
        .collect();
    SpaceView {
        list,
        offers,
        bins,
        things,
        drives,
        system: places.windows.get(..3).unwrap_or("").to_uppercase(),
    }
}

// ---- apps ----

#[derive(Serialize)]
pub struct AppsView {
    apps: Vec<AppView>,
    drives: Vec<Scope>,
    /// Folders the user sorted, each with the app's name or nothing.
    answers: Vec<(String, String)>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppView {
    name: String,
    maker: String,
    /// `app`, `game`, `tool`, `windows` or `unknown`
    kind: &'static str,
    parts: Vec<String>,
    steam_id: String,
    icons: Vec<String>,
    spots: Vec<SpotView>,
}

#[derive(Serialize)]
pub struct SpotView {
    path: String,
    bytes: u64,
    /// `program`, `data`, `yours` or `elsewhere`
    role: &'static str,
    /// `none`, `name`, `rule`, `recorded` or `you`
    how: &'static str,
    modified: i64,
    /// How much of it the Free up space page offers to clear.
    clear: u64,
    /// What it is and what to do about it, when that is worth saying.
    tip: Option<String>,
    files: u64,
    /// The biggest things in it.
    inside: Vec<Peek>,
}

/// The few biggest things in a folder that are worth naming. A folder that is
/// nearly all there is gives way to what is in it.
fn biggest(t: &Tree, id: DirId, deep: u32) -> Vec<(Peek, bool)> {
    let least = (t.dirs[id as usize].total_bytes / 25).max(1);
    let dirs = t.child_dirs(id).iter().take(3).map(|&c| {
        let d = &t.dirs[c as usize];
        (d.total_bytes, d.name, Some(c))
    });
    let files = t.child_files(id).iter().take(3).map(|&f| {
        let f = &t.files[f as usize];
        (f.bytes, f.name, None)
    });
    let mut all: Vec<_> = dirs.chain(files).filter(|i| i.0 >= least).collect();
    all.sort_by_key(|i| std::cmp::Reverse(i.0));
    all.truncate(3);
    if let (&[(_, _, Some(only))], true) = (&all[..], deep > 0) {
        let inner = biggest(t, only, deep - 1);
        // Loose files say less than the name of the folder they are in.
        if inner.iter().filter(|i| i.1).count() > 1 {
            return inner;
        }
    }
    all.into_iter()
        .map(|(bytes, name, dir)| {
            let name = t.name_text(name);
            (Peek { name, bytes }, dir.is_some())
        })
        .collect()
}

pub fn apps(store: &Store) -> AppsView {
    let facts = facts(store);
    let connected = store.connected();
    let drives = connected
        .into_iter()
        .map(|(v, d)| Scope {
            root: v.root,
            bytes: d.scanned.as_ref().map(|s| s.tree.dirs[0].total_bytes),
        })
        .collect();
    let scans = scans(store);
    let trees: Vec<(&str, &Tree)> = scans.iter().map(|(r, s)| (r.as_str(), &s.tree)).collect();
    let mut all = facts.apps.clone();
    // An app removed since the scan should not turn up as something left behind.
    for a in &mut all {
        a.spots.retain(|s| {
            let seen = std::fs::symlink_metadata(&s.path);
            s.bytes > 0 && !seen.is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        });
    }
    all.retain(|a| !a.spots.is_empty());

    // Each offer counts once, for the closest folder around it.
    let mut clear: HashMap<(usize, usize), u64> = HashMap::new();
    for o in &facts.offers {
        let spots = all
            .iter()
            .enumerate()
            .flat_map(|(a, app)| app.spots.iter().enumerate().map(move |(n, s)| ((a, n), s)));
        let closest = spots
            .filter(|(_, s)| within(&o.path, &s.path))
            .max_by_key(|(_, s)| s.path.len());
        if let Some((at, _)) = closest {
            *clear.entry(at).or_default() += o.bytes;
        }
    }
    let advise = |s: &apps::Spot| {
        let (root, t) = trees.iter().find(|t| within(&s.path, t.0))?;
        let (what, advice) = tip(t, root, &s.path).filter(|_| s.bytes >= WORTH_SHOWING)?;
        Some(format!("{what} {advice}"))
    };
    let look = |s: &apps::Spot| {
        let (root, t) = trees.iter().find(|t| within(&s.path, t.0))?;
        let id = lookup(t, root, &s.path)?;
        let inside = biggest(t, id, 4).into_iter().map(|i| i.0).collect();
        Some((t.dirs[id as usize].total_files, inside))
    };
    let apps = all
        .into_iter()
        .enumerate()
        .map(|(a, app)| AppView {
            kind: word(app.kind),
            spots: app
                .spots
                .into_iter()
                .enumerate()
                .map(|(n, s)| (n, look(&s).unwrap_or_default(), s))
                .map(|(n, (files, inside), s)| SpotView {
                    tip: advise(&s),
                    files,
                    inside,
                    clear: clear.get(&(a, n)).map_or(0, |&c| c.min(s.bytes)),
                    bytes: s.bytes,
                    role: match s.role {
                        Role::Program => "program",
                        Role::Data => "data",
                        Role::Yours => "yours",
                        Role::Elsewhere => "elsewhere",
                    },
                    how: match s.how {
                        How::None => "none",
                        How::Name => "name",
                        How::Rule => "rule",
                        How::Recorded => "recorded",
                        How::You => "you",
                    },
                    modified: unix(s.newest),
                    path: s.path,
                })
                .collect(),
            name: app.name,
            maker: app.maker,
            parts: app.parts,
            steam_id: app.steam_id,
            icons: app.icons,
        })
        .collect();
    AppsView {
        apps,
        drives,
        answers: store.answers().into_iter().collect(),
    }
}

// ---- what changed ----

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangesView {
    root: String,
    scanned_at: i64,
    /// What Windows said was in use at the scan, to notice changes since.
    used: u64,
    /// In use, but where only Windows can look.
    hidden: u64,
    /// Files that appeared lately, for a few spans of time. Empty if the scan
    /// is from before DiskLens noted that.
    fresh: Vec<FreshView>,
    since: Vec<SinceView>,
}

#[derive(Serialize)]
pub struct FreshView {
    days: i64,
    bytes: u64,
    rows: Vec<FreshRow>,
}

#[derive(Serialize)]
pub struct FreshRow {
    path: String,
    bytes: u64,
    files: usize,
    biggest: Vec<String>,
    newest: i64,
    app: Option<Who>,
    tip: Option<String>,
    /// In the temporary files folder.
    temp: bool,
}

/// A comparison with one earlier scan.
#[derive(Serialize)]
pub struct SinceView {
    /// `last`, `day`, `week`, `month` or `first`
    key: &'static str,
    at: i64,
    delta: i64,
    hidden: i64,
    /// The change in places the user left out.
    skipped: i64,
    rows: Vec<ChangeRow>,
}

#[derive(Serialize)]
pub struct ChangeRow {
    path: String,
    delta: i64,
    before: Option<u64>,
    after: Option<u64>,
    loose: bool,
    app: Option<Who>,
}

pub fn changes(store: &Store) -> Vec<ChangesView> {
    const DAY: i64 = 86400;
    let facts = facts(store);
    let places = &facts.places;
    let drives: Vec<_> = store
        .connected()
        .into_iter()
        .filter_map(|(v, d)| Some((v, d.full?, d.scanned?)))
        .collect();
    let left_out = store.left_out();
    let who = |path: &str| facts.who(path);
    let history = store.history();
    let now = crate::store::now();

    drives
        .iter()
        .map(|(v, s, shown)| {
            // Compared as a whole, since that is how earlier scans were kept.
            let (tree, root) = (&s.tree, v.root.as_str());
            let of = |days| {
                let when = now - days * DAY..i64::MAX;
                fresh_view(&facts, root, &shown.tree, days, when)
            };
            let fresh = [1, 3, 7, 30].into_iter().filter_map(of).collect();

            let kept = history
                .as_ref()
                .and_then(|h| h.snapshots(&s.info.volume_id).ok())
                .unwrap_or_default();
            let hidden_in = |used: u64, seen: u64| used as i64 - seen as i64;
            // An administrator's scan sees the restore points too. They count
            // as hidden all the same, so the two kinds of scan can be compared.
            let points = format!("{root}System Volume Information");
            let points_now = clean::lookup(tree, root, &points)
                .map_or(0, |id| tree.dirs[id as usize].total_bytes);
            // Emptying a bin changes the totals, but not what was hidden.
            let hidden = kept
                .iter()
                .find(|k| k.taken_at == s.info.scanned_at)
                .map_or(hidden_in(s.info.used, tree.dirs[0].total_bytes), |k| {
                    hidden_in(k.used, k.scanned)
                });
            let old: Vec<_> = kept
                .iter()
                .filter(|k| k.taken_at < s.info.scanned_at)
                .collect();
            let by = |age: i64| {
                let want = s.info.scanned_at - age;
                old.iter().rev().find(|k| k.taken_at <= want).copied()
            };
            let bases = [
                ("last", old.last().copied()),
                ("day", by(DAY * 5 / 6)),
                ("week", by(DAY * 13 / 2)),
                ("month", by(DAY * 28)),
                ("first", old.first().copied()),
            ];
            let mut used = Vec::new();
            let mut since = Vec::new();
            for (key, base) in bases {
                let Some(base) = base.filter(|b| !used.contains(&b.id)) else {
                    continue;
                };
                used.push(base.id);
                let sizes = history.as_ref().and_then(|h| h.sizes(base.id).ok());
                let hidden = hidden - hidden_in(base.used, base.scanned);
                let rows = changes::compare(&sizes.unwrap_or_default(), tree, root, places);
                let (moved, rows): (Vec<_>, Vec<_>) =
                    rows.into_iter().partition(|r| within(&r.path, &points));
                let hidden_too: i64 = moved.iter().map(|r| r.delta).sum();
                let (skipped, rows): (Vec<_>, Vec<_>) = rows
                    .into_iter()
                    .partition(|r| is_left_out(&left_out, &r.path));
                since.push(SinceView {
                    key,
                    at: base.taken_at,
                    delta: tree.dirs[0].total_bytes as i64 - base.scanned as i64 + hidden,
                    hidden: hidden + hidden_too,
                    skipped: skipped.iter().map(|r| r.delta).sum(),
                    rows: rows
                        .into_iter()
                        .map(|c| ChangeRow {
                            app: who(&c.path),
                            path: c.path,
                            delta: c.delta,
                            before: c.before,
                            after: c.after,
                            loose: c.loose,
                        })
                        .collect(),
                });
            }
            ChangesView {
                root: v.root.clone(),
                scanned_at: s.info.scanned_at,
                used: s.info.used,
                hidden: hidden.max(0) as u64 + points_now,
                fresh,
                since,
            }
        })
        .collect()
}

/// New files on one drive between two moments, in seconds since 1970.
fn fresh_view(
    facts: &Facts,
    root: &str,
    tree: &Tree,
    days: i64,
    when: Range<i64>,
) -> Option<FreshView> {
    let places = &facts.places;
    let when = file_time(when.start)..file_time(when.end);
    let (bytes, rows) = changes::fresh(tree, root, places, when)?;
    let rows = rows.into_iter().map(|r| FreshRow {
        app: facts.who(&r.path),
        tip: fresh_tip(tree, root, &r),
        temp: within(&r.path, &places.temp),
        newest: unix(r.newest),
        path: r.path,
        bytes: r.bytes,
        files: r.files,
        biggest: r.biggest,
    });
    Some(FreshView {
        days,
        bytes,
        rows: rows.collect(),
    })
}

/// New files between two moments, for every drive.
pub fn arrived(store: &Store, from: i64, to: i64) -> Vec<(String, FreshView)> {
    let facts = facts(store);
    let scans = scans(store).into_iter();
    scans
        .filter_map(|(root, s)| {
            let view = fresh_view(&facts, &root, &s.tree, 0, from..to)?;
            Some((root, view))
        })
        .collect()
}

fn fresh_tip(t: &Tree, root: &str, r: &changes::Fresh) -> Option<String> {
    let (what, advice) = tip(t, root, &r.path).filter(|_| r.bytes >= WORTH_SHOWING)?;
    Some(format!("{what} {advice}"))
}
