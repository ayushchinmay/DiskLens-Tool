//! Works out which app each folder belongs to, so one app spread over
//! Program Files, AppData and Documents shows up as one thing.
//!
//! The strongest proof wins: what the user said, a Store package name, an
//! install folder Windows recorded, a rule in [`known`], then a matching name.
//! A folder that matches nothing is never guessed at. It becomes an unknown,
//! which is where leftovers from removed apps end up.

mod known;

use crate::clean::{join, lookup, path_now};
use crate::installed::{Installed, Source};
use crate::places::{within, Places};
use crate::tree::{DirId, Tree, LINK};
use known::{BROAD, GENERIC, KNOWN, SHARED, WINDOWS};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    App,
    Game,
    /// A tool that doesn't register itself with Windows.
    Tool,
    Windows,
    /// Nothing installed matches.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    /// Files the installer put there.
    Program,
    /// Settings, downloads and caches the app keeps.
    Data,
    /// Documents and saved games.
    Yours,
    /// Kept somewhere else on a drive, in a folder named after the app.
    Elsewhere,
}

/// How a folder was matched, weakest first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum How {
    /// Nothing matched. The folder's own name is all there is.
    None,
    Name,
    Rule,
    /// Windows, the Store, Steam or Epic recorded it.
    Recorded,
    You,
}

#[derive(Clone, Debug)]
pub struct Spot {
    pub path: String,
    pub bytes: u64,
    pub role: Role,
    pub how: How,
    /// All of it is this app's. Otherwise it may hold things of others too,
    /// such as a folder named after the maker.
    pub own: bool,
    /// Last change inside, in Windows file time.
    pub newest: i64,
}

#[derive(Clone, Debug)]
pub struct App {
    pub name: String,
    pub maker: String,
    pub kind: Kind,
    /// What the row covers, when it is a maker's whole set of apps.
    pub parts: Vec<String>,
    /// Everything installed that this covers.
    pub items: Vec<Installed>,
    /// Where its picture may be found, best first, for [`crate::icon`].
    pub icons: Vec<String>,
    pub spots: Vec<Spot>,
    pub bytes: u64,
    pub newest: i64,
}

/// The user's own answers: folder path in lower case, and the app's name, or
/// nothing when it isn't an app's folder.
pub type Answers = BTreeMap<String, String>;

/// Sorts the app folders on the scanned drives into apps, biggest first.
/// Each scan comes with the letter its drive has now.
pub fn apps(
    scans: &[(&str, &Tree)],
    places: &Places,
    installed: &[Installed],
    answers: &Answers,
) -> Vec<App> {
    let mut book = Book {
        scans,
        places,
        answers,
        owners: Vec::new(),
        by_name: HashMap::new(),
        spots: HashMap::new(),
    };
    book.list_owners(installed);
    book.record_folders(installed);
    book.walk_shelves();
    book.finish()
}

// ---- names ----

/// Letters and digits only, in lower case.
pub fn key(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// `Plex Media Server 1.43.5 (x64)` is just `Plex Media Server`.
fn plain_name(name: &str) -> String {
    let name = name.strip_prefix("Uninstall ").unwrap_or(name);
    let mut depth = 0;
    let no_brackets: String = name
        .chars()
        .filter(|&c| {
            depth += (c == '(') as i32;
            let keep = depth == 0 && !matches!(c, '™' | '®' | '©');
            depth -= (c == ')') as i32;
            keep
        })
        .collect();
    let version = |w: &str| {
        let digits = w.chars().any(|c| c.is_ascii_digit());
        digits && w.contains('.') && !w.starts_with('.')
            || ["version", "x64", "x86", "64-bit", "32-bit", "-"].contains(&w)
            || w.len() == 5 && w.as_bytes()[2] == b'-' && !digits
    };
    let words: Vec<&str> = no_brackets
        .split_whitespace()
        .filter(|w| !version(&w.to_lowercase()))
        .collect();
    if words.is_empty() {
        name.trim().to_string()
    } else {
        words.join(" ")
    }
}

/// `Docker Inc.` is just `docker`.
pub(crate) fn maker_key(maker: &str) -> String {
    const WORDS: &[&str] = &[
        "inc",
        "llc",
        "ltd",
        "limited",
        "corp",
        "corporation",
        "co",
        "company",
        "gmbh",
        "ab",
        "ag",
        "sa",
        "bv",
        "pty",
        "foundation",
        "electronics",
        "technologies",
        "software",
        "communications",
        "labs",
        "team",
        "the",
        "project",
    ];
    let maker = maker.split(['<', '(']).next().unwrap_or("");
    let words: Vec<String> = maker
        .split([' ', ',', '.'])
        .map(key)
        .filter(|w| !w.is_empty())
        .collect();
    let kept: String = words
        .iter()
        .filter(|w| !WORDS.contains(&w.as_str()))
        .map(String::as_str)
        .collect();
    if kept.is_empty() {
        words.concat()
    } else {
        kept
    }
}

fn useful(k: &str) -> bool {
    k.chars().count() >= 2 && !GENERIC.contains(&k) && !k.chars().all(|c| c.is_ascii_digit())
}

fn no_end_digits(k: &str) -> &str {
    let t = k.trim_end_matches(|c: char| c.is_ascii_digit());
    if t.len() >= 3 {
        t
    } else {
        k
    }
}

/// The names a folder could stand for, best first.
/// `arduino-ide-updater` is `arduinoide`, and `ai.opencode.desktop` is `opencode`.
fn folder_keys(name: &str) -> Vec<String> {
    let mut out = vec![key(name)];
    let low = name.to_lowercase();
    let low = low.trim_start_matches('.');
    let mut parts: Vec<&str> = low.split('.').collect();
    const DOMAINS: &[&str] = &["com", "org", "net", "io", "ai", "xyz", "air", "app", "dev"];
    if parts.len() >= 3 && DOMAINS.contains(&parts[0]) {
        parts.retain(|p| !DOMAINS.contains(p));
        // The app usually comes after its maker.
        out = parts.iter().rev().map(|p| key(p)).collect();
    }
    for end in [
        "-updater", " updater", "_updater", "-desktop", "-app", ".old", "_bkp", "beta", "game",
        "launcher", "-nodejs",
    ] {
        if let Some(short) = low.strip_suffix(end) {
            out.push(key(short));
        }
    }
    for k in out.clone() {
        out.push(no_end_digits(&k).to_string());
    }
    out.retain(|k| useful(k));
    let mut seen = HashSet::new();
    out.retain(|k| seen.insert(k.clone()));
    out
}

/// What really is one app's own folder, out of what was recorded for it.
/// That can be far too wide, or only point at a helper.
pub(crate) fn its_own(folder: &str, p: &Places) -> Option<String> {
    const NOT_ITS_OWN: &[&str] = &[
        "\\package cache",
        "\\common files",
        "\\steam\\games",
        "\\user data",
        "\\installshield",
        "\\installer information",
        "\\difx",
        "\\microsoft\\edgewebview",
    ];

    let low = folder.to_lowercase();
    if low.get(1..3) != Some(":\\")
        || within(folder, &p.windows)
        || NOT_ITS_OWN.iter().any(|n| low.contains(n))
    {
        return None;
    }
    let mut at = folder.trim_end_matches('\\').to_string();
    // `App\bin` and `App\Application` are parts of `App`.
    while let Some((up, leaf)) = crate::clean::split(&at) {
        let part = GENERIC.contains(&key(leaf).as_str());
        if !part || up.len() <= 3 {
            break;
        }
        at = up.to_string();
    }
    let wide = [&p.home, &p.local, &p.roaming, &p.program_data, &p.documents];
    let too_wide = at.len() <= 3
        || wide.iter().any(|w| within(w, &at))
        || p.programs.iter().any(|w| within(w, &at))
        || at.eq_ignore_ascii_case(&format!("{}\\Programs", p.local));
    (!too_wide).then_some(at)
}

/// The names an installed app and its folders go by.
pub(crate) fn names_of(a: &Installed) -> Vec<String> {
    let mine = key(&plain_name(&a.name));
    let mut keys = vec![mine.clone(), no_end_digits(&mine).to_string()];
    if let Some(short) = mine.strip_prefix(&maker_key(&a.maker)) {
        if short.len() >= 4 {
            keys.extend([short.to_string(), no_end_digits(short).to_string()]);
        }
    }
    keys.extend(a.also.iter().map(|s| key(s)).filter(|k| k.len() >= 4));
    keys.retain(|k| useful(k));
    keys
}

// ---- owners ----

struct Owner {
    name: String,
    maker: String,
    kind: Kind,
    parts: Vec<String>,
    items: Vec<Installed>,
    keys: Vec<String>,
    /// One of the keys that only its maker goes by.
    lent: String,
    packages: Vec<String>,
    icons: Vec<String>,
}

struct Found {
    path: String,
    owner: usize,
    role: Role,
    how: How,
    own: bool,
    at: (usize, DirId),
}

struct Book<'a> {
    scans: &'a [(&'a str, &'a Tree)],
    places: &'a Places,
    answers: &'a Answers,
    owners: Vec<Owner>,
    /// Owner by the key of its name.
    by_name: HashMap<String, usize>,
    /// Matched folders, by path in lower case.
    spots: HashMap<String, Found>,
}

const MINE: &str = "windows";

impl Book<'_> {
    fn owner(&mut self, name: &str, maker: &str, kind: Kind) -> usize {
        if let Some(&n) = self.by_name.get(&key(name)) {
            return n;
        }
        let n = self.owners.len();
        self.by_name.insert(key(name), n);
        self.owners.push(Owner {
            name: name.to_string(),
            maker: maker.to_string(),
            kind,
            parts: Vec::new(),
            items: Vec::new(),
            keys: Vec::new(),
            lent: String::new(),
            packages: Vec::new(),
            icons: Vec::new(),
        });
        n
    }

    fn windows(&mut self) -> usize {
        self.owner("Windows", "Microsoft", Kind::Windows)
    }

    fn list_owners(&mut self, installed: &[Installed]) {
        self.windows();
        // Makers with a folder of their own name that several apps share.
        let mut shared: HashMap<String, HashSet<String>> = HashMap::new();
        for a in installed {
            if a.source == Source::Windows {
                let all = shared.entry(maker_key(&a.maker)).or_default();
                all.insert(key(&plain_name(&a.name)));
            }
        }
        let on_shelves = self.names_on_shelves();
        shared.retain(|m, apps| {
            apps.len() > 1 && !BROAD.contains(&m.as_str()) && on_shelves.contains_key(m)
        });

        for a in installed {
            let name = plain_name(&a.name);
            let mine = key(&name);
            let maker = maker_key(&a.maker);
            let known = KNOWN.iter().find(|k| k.covers(&mine, &maker));
            let system = a.source == Source::Store && self.part_of_windows(a);
            let n = if let Some(k) = known {
                self.owner(k.name, &a.maker, Kind::App)
            } else if system || mine == MINE || a.name.starts_with("Windows Driver Package") {
                self.windows()
            } else if shared.contains_key(&maker) {
                // Spelled the way its folder is.
                let n = self.owner(&on_shelves[&maker], &a.maker, Kind::App);
                self.by_name.insert(format!("maker {maker}"), n);
                n
            } else {
                self.owner(&name, &a.maker, Kind::App)
            };
            let o = &mut self.owners[n];
            // Steam also lists shared parts of itself as if they were games.
            if matches!(a.source, Source::Steam | Source::Epic) && known.is_none() {
                o.kind = Kind::Game;
            }
            if o.kind == Kind::Windows {
                o.packages
                    .extend((!a.package.is_empty()).then(|| a.package.to_lowercase()));
                continue;
            }
            o.items.push(a.clone());
            if o.maker.is_empty() {
                o.maker = a.maker.clone();
            }
            if !a.icon.is_empty() && !o.icons.contains(&a.icon) {
                let first = key(&o.name) == mine;
                o.icons
                    .insert(if first { 0 } else { o.icons.len() }, a.icon.clone());
            }
            if !o.parts.contains(&name) {
                o.parts.push(name);
            }
            let mut keys = names_of(a);
            keys.retain(|k| !o.keys.contains(k));
            o.keys.extend(keys);
            o.packages
                .extend((!a.package.is_empty()).then(|| a.package.to_lowercase()));
        }
        // A maker with a single app can lend it its name.
        let mut made: HashMap<String, Vec<usize>> = HashMap::new();
        for (n, o) in self.owners.iter().enumerate() {
            let m = maker_key(&o.maker);
            if useful(&m) && !BROAD.contains(&m.as_str()) {
                made.entry(m).or_default().push(n);
            }
        }
        for (m, who) in made {
            if let [only] = who[..] {
                let o = &mut self.owners[only];
                if !o.keys.contains(&m) {
                    o.lent = m.clone();
                    o.keys.push(m);
                }
            }
        }
    }

    fn part_of_windows(&self, a: &Installed) -> bool {
        let id = a.package.to_lowercase();
        let named = [
            "microsoft.",
            "microsoftwindows.",
            "microsoftcorporationii.",
            "windows.",
        ];
        named.iter().any(|s| id.starts_with(s))
            || is_guid(id.split('_').next().unwrap_or(""))
            || (!a.folders.is_empty() && a.folders.iter().all(|f| within(f, &self.places.windows)))
    }

    /// Folders that were recorded when something was installed.
    fn record_folders(&mut self, installed: &[Installed]) {
        for a in installed {
            let name = key(&plain_name(&a.name));
            let maker = maker_key(&a.maker);
            let n = KNOWN
                .iter()
                .find(|k| k.covers(&name, &maker))
                .and_then(|k| self.by_name.get(&key(k.name)))
                .or_else(|| self.by_name.get(&format!("maker {maker}")))
                .or_else(|| self.by_name.get(&name));
            let Some(&n) = n else { continue };
            for (i, f) in a.folders.iter().enumerate() {
                // Steam and Epic know exactly where their games are.
                let game = matches!(a.source, Source::Steam | Source::Epic);
                let ok = |f: &String| game || !self.belongs_to_another(f, n);
                if let Some(f) = self.sane(f).filter(ok) {
                    let steam_extra = a.source == Source::Steam && i > 0;
                    let role = if steam_extra {
                        Role::Data
                    } else {
                        Role::Program
                    };
                    self.put(f, n, role, How::Recorded);
                }
            }
        }
        let models = self.places.settings.get("OLLAMA_MODELS");
        if let Some(models) = models.and_then(|m| self.sane(m)) {
            let n = self.owner("Ollama", "", Kind::Tool);
            self.put(models, n, Role::Data, How::Recorded);
        }
    }

    /// Some apps borrow an icon from inside another app's folder.
    fn belongs_to_another(&self, folder: &str, n: usize) -> bool {
        folder.split('\\').skip(1).any(|part| {
            let part = key(part);
            let owner = KNOWN.iter().find(|k| k.owns(&part));
            owner.is_some_and(|k| self.by_name.get(&key(k.name)).is_some_and(|&o| o != n))
        })
    }

    fn sane(&self, folder: &str) -> Option<String> {
        its_own(folder, self.places)
    }

    fn put(&mut self, path: String, owner: usize, role: Role, how: How) {
        self.put_as(path, owner, role, how, true);
    }

    fn put_as(&mut self, path: String, owner: usize, role: Role, how: How, own: bool) {
        let Some(at) = self.find(&path) else { return };
        let found = Found {
            path: path_now(self.scans[at.0].1, at.1, self.scans[at.0].0),
            owner,
            role,
            how,
            own,
            at,
        };
        let leaf = folder_keys(path.rsplit('\\').next().unwrap_or(""));
        let fits = |o: usize| leaf.iter().any(|k| self.owners[o].keys.contains(k));
        let id = found.path.to_lowercase();
        let better = match self.spots.get(&id) {
            None => true,
            Some(old) if old.owner == owner => how > old.how,
            // Two apps recorded the same folder: the one it is named after.
            Some(old) => how > old.how || (how == old.how && fits(owner) && !fits(old.owner)),
        };
        if better {
            self.spots.insert(id, found);
        }
    }

    fn find(&self, path: &str) -> Option<(usize, DirId)> {
        let hit = self.scans.iter().enumerate();
        hit.filter_map(|(n, (root, t))| Some((n, lookup(t, root, path)?)))
            .next()
    }

    fn inside(&self, path: &str) -> Vec<String> {
        let Some((n, id)) = self.find(path) else {
            return Vec::new();
        };
        let t = self.scans[n].1;
        t.child_dirs(id)
            .iter()
            .map(|&c| &t.dirs[c as usize])
            .filter(|d| d.flags & LINK == 0)
            .map(|d| t.name_text(d.name))
            .collect()
    }

    // ---- shelves ----

    /// Folders where each item belongs to some app.
    fn shelves(&self) -> Vec<(String, Role)> {
        let p = self.places;
        let mut out: Vec<(String, Role)> = p
            .programs
            .iter()
            .map(|d| (d.clone(), Role::Program))
            .collect();
        out.push((format!("{}\\Programs", p.local), Role::Program));
        for (root, _) in self.scans {
            let d = format!("{root}Program Files");
            if !p.programs.iter().any(|x| x.eq_ignore_ascii_case(&d)) {
                out.push((d, Role::Program));
            }
        }
        for d in [&p.local, &p.roaming, &p.program_data] {
            out.push((d.clone(), Role::Data));
        }
        out.push((format!("{}\\AppData\\LocalLow", p.home), Role::Data));
        out.push((format!("{}\\My Games", p.documents), Role::Yours));
        out.push((p.saved_games.clone(), Role::Yours));
        out
    }

    fn names_on_shelves(&self) -> HashMap<String, String> {
        let all = self.shelves();
        all.iter()
            .flat_map(|(s, _)| self.inside(s))
            .map(|n| (key(&n), n))
            .collect()
    }

    fn walk_shelves(&mut self) {
        let shelves = self.shelves();
        for (shelf, role) in &shelves {
            for name in self.inside(shelf) {
                // `Local\Programs` is a shelf on another one, and nobody's own.
                let path = join(shelf, &name);
                if !shelves.iter().any(|s| s.0.eq_ignore_ascii_case(&path)) {
                    self.place(shelf, &name, *role, true);
                }
            }
        }
        let p = self.places;
        for name in self.inside(&p.home) {
            // Only dot folders are sure to belong to a tool.
            let dot = name.starts_with('.');
            let role = if dot { Role::Data } else { Role::Elsewhere };
            self.place(&p.home, &name, role, dot);
        }
        for name in self.inside(&p.documents) {
            self.place(&p.documents, &name, Role::Yours, false);
        }
        self.store_folders();
        self.game_folders();
        // People also keep apps and their data at the top of other drives.
        for (root, _) in self.scans {
            for name in self.inside(root) {
                let shelf = [
                    "softwares",
                    "software",
                    "apps",
                    "programs",
                    "tools",
                    "portable",
                ]
                .contains(&key(&name).as_str());
                if shelf {
                    let shelf = join(root, &name);
                    for name in self.inside(&shelf) {
                        self.place(&shelf, &name, Role::Elsewhere, false);
                    }
                } else if name.eq_ignore_ascii_case("System Volume Information") {
                    let w = self.windows();
                    self.put(join(root, &name), w, Role::Elsewhere, How::Rule);
                } else if !name.starts_with('$') {
                    self.place(root, &name, Role::Elsewhere, false);
                }
            }
        }
        let w = self.windows();
        self.put(p.windows.clone(), w, Role::Program, How::Recorded);
    }

    /// Finds the owner of one folder. `sure` means it belongs to some app, so
    /// it is worth listing even when nothing matches.
    fn place(&mut self, shelf: &str, name: &str, role: Role, sure: bool) {
        let path = join(shelf, name);
        if self.answers.contains_key(&path.to_lowercase())
            || self.spots.contains_key(&path.to_lowercase())
        {
            return;
        }
        let plain = key(name);
        let in_appdata = role == Role::Data && sure;
        if sure && plain == "temp" {
            let n = self.owner("Temporary files", "", Kind::Windows);
            return self.put(path, n, role, How::Rule);
        }
        if sure && WINDOWS.contains(&plain.as_str()) {
            let w = self.windows();
            return self.put(path, w, role, How::Rule);
        }
        if sure && BROAD.contains(&plain.as_str()) {
            return self.open(&path, name, role);
        }
        if sure && SHARED.contains(&plain.as_str()) {
            return self.open(&path, name, role);
        }
        let keys = folder_keys(name);
        if let Some((n, how, own)) = self.named(&keys, sure) {
            if plain.starts_with("wsl") {
                // Docker keeps its virtual disk in here too.
                for child in self.inside(&path) {
                    self.place(&path, &child, role, false);
                }
            }
            return self.put_as(path, n, role, how, own);
        }
        if !sure {
            return;
        }
        // Recorded folders further inside say whose this is.
        let low = format!("{}\\", path.to_lowercase());
        let inside: HashSet<usize> = self
            .spots
            .iter()
            .filter(|(k, _)| k.starts_with(&low))
            .map(|(_, f)| f.owner)
            .collect();
        if inside.len() == 1 && !in_appdata {
            let n = *inside.iter().next().unwrap();
            return self.put_as(path, n, role, How::Recorded, false);
        }
        // `Studio\Game`: the maker means nothing here, but the game does.
        let children = self.inside(&path);
        let mut hits = HashSet::new();
        for c in children.iter().take(20) {
            // Only by its own name: a folder called `steam` proves nothing.
            let hit = self.named(&folder_keys(c), false);
            hits.extend(hit.filter(|h| h.1 == How::Name).map(|h| h.0));
        }
        hits.retain(|&n| self.owners[n].kind != Kind::Windows);
        if hits.len() == 1 && children.len() <= 3 {
            let n = *hits.iter().next().unwrap();
            return self.put_as(path, n, role, How::Name, false);
        }
        let n = self.unknown(name, &keys);
        self.put(path, n, role, How::None);
    }

    fn unknown(&mut self, name: &str, keys: &[String]) -> usize {
        let id = keys.first().cloned().unwrap_or_else(|| key(name));
        if let Some(&n) = self.by_name.get(&id) {
            let o = &mut self.owners[n];
            // `Halo Infinite` reads better than `HaloInfinite`.
            if o.kind == Kind::Unknown && name.contains(' ') && !o.name.contains(' ') {
                o.name = shown(name);
            }
            return n;
        }
        let n = self.owner(&shown(name), "", Kind::Unknown);
        self.by_name.insert(id, n);
        for k in keys {
            self.by_name.entry(k.clone()).or_insert(n);
        }
        n
    }

    /// The owner that goes by one of these names, and whether that says enough
    /// to call all of the folder its own.
    fn named(&mut self, keys: &[String], sure: bool) -> Option<(usize, How, bool)> {
        for k in keys {
            if let Some(known) = KNOWN.iter().find(|n| n.owns(k)) {
                // Common words only count where apps keep their folders.
                let n = match self.by_name.get(&key(known.name)) {
                    // The user's own folder is never called a leftover.
                    Some(&n) if !sure && self.owners[n].kind == Kind::Unknown => continue,
                    Some(&n) => n,
                    None if sure => {
                        let kind = if known.who.is_empty() {
                            Kind::Tool
                        } else {
                            Kind::Unknown
                        };
                        self.owner(known.name, "", kind)
                    }
                    None => continue,
                };
                return Some((n, How::Rule, true));
            }
            let listed = |o: &Owner| !matches!(o.kind, Kind::Unknown | Kind::Windows);
            let exact = |o: &Owner| listed(o) && o.keys.contains(k);
            if let Some(n) = self.owners.iter().position(exact) {
                return Some((n, How::Name, self.owners[n].lent != *k));
            }
            // `GoogleEarth` belongs to `Google Earth Pro`.
            if sure && k.len() >= 6 && !BROAD.iter().any(|b| k.starts_with(b)) {
                let near = |o: &&Owner| {
                    let close = |a: &String| a.len() >= 6 && (a.starts_with(k) || k.starts_with(a));
                    listed(o) && o.keys.iter().any(close)
                };
                let mut hits = self.owners.iter().enumerate().filter(|(_, o)| near(o));
                if let (Some((n, _)), None) = (hits.next(), hits.next()) {
                    // `Cool-updater` is as good as `Cool`.
                    let o = &self.owners[n];
                    let own = keys.iter().any(|k| o.keys.contains(k) && o.lent != *k);
                    return Some((n, How::Name, own));
                }
            }
        }
        None
    }

    /// A folder many unrelated apps share, such as `AppData\Local\Google`.
    fn open(&mut self, path: &str, name: &str, role: Role) {
        let maker = key(name);
        for child in self.inside(path) {
            let low = join(path, &child).to_lowercase();
            if self.spots.contains_key(&low) || self.answers.contains_key(&low) {
                continue;
            }
            let mut keys: Vec<String> = Vec::new();
            for k in folder_keys(&child) {
                keys.extend([format!("{maker}{k}"), k]);
            }
            if let Some((n, how, own)) = self.named(&keys, false) {
                self.put_as(join(path, &child), n, role, how, own);
            }
        }
        let n = match maker.as_str() {
            "google" => self.owner("Other Google files", "Google", Kind::App),
            m if SHARED.contains(&m) => self.owner("Shared by several tools", "", Kind::Tool),
            _ => self.windows(),
        };
        self.put(path.to_string(), n, role, How::Rule);
    }

    /// Store apps keep their data under their exact package name.
    fn store_folders(&mut self) {
        let shelf = format!("{}\\Packages", self.places.local);
        for name in self.inside(&shelf) {
            let low = name.to_lowercase();
            let path = join(&shelf, &name);
            let owner = self.owners.iter().position(|o| o.packages.contains(&low));
            let id = name.split('_').next().unwrap_or(&name).to_string();
            let system = ["microsoft", "windows", "ncsiuwpapp"]
                .iter()
                .any(|s| low.starts_with(s));
            if let Some(n) = owner {
                self.put(path, n, Role::Data, How::Recorded);
            } else if low.starts_with("cr.sb.") {
                // Chrome's own walled-off helpers.
                if let Some(&n) = self.by_name.get("googlechrome") {
                    self.put(path, n, Role::Data, How::Rule);
                }
            } else if system || is_guid(&id) {
                let w = self.windows();
                self.put(path, w, Role::Data, How::Rule);
            } else {
                let name = id.rsplit('.').next().unwrap_or(&id).to_string();
                self.place_as(path, &name);
            }
        }
    }

    fn place_as(&mut self, path: String, name: &str) {
        let keys = folder_keys(name);
        let (n, how, own) = match self.named(&keys, true) {
            Some(hit) => hit,
            None => (self.unknown(name, &keys), How::None, true),
        };
        self.put_as(path, n, Role::Data, how, own);
    }

    /// Games no launcher mentions any more, and Xbox games.
    fn game_folders(&mut self) {
        for (root, tree) in self.scans {
            let mut shelves = vec![format!("{root}XboxGames")];
            for d in 0..tree.dirs.len() as DirId {
                let name = tree.dirs[d as usize].name;
                if name.len == 9 && tree.name_text(name).eq_ignore_ascii_case("steamapps") {
                    shelves.push(format!("{}\\common", path_now(tree, d, root)));
                }
            }
            for shelf in shelves {
                let xbox = shelf.ends_with("XboxGames");
                for name in self.inside(&shelf) {
                    let path = join(&shelf, &name);
                    if self.spots.contains_key(&path.to_lowercase()) || name == "GameSave" {
                        continue;
                    }
                    let n = match self.named(&folder_keys(&name), false) {
                        Some((n, ..)) => n,
                        None if xbox => self.owner(&name, "", Kind::Game),
                        None => self.unknown(&name, &folder_keys(&name)),
                    };
                    self.put(path, n, Role::Program, How::Recorded);
                }
            }
        }
    }

    // ---- adding up ----

    fn finish(mut self) -> Vec<App> {
        for (path, name) in self.answers {
            self.spots.remove(path);
            if !name.is_empty() {
                let n = self.owner(name, "", Kind::App);
                self.put(path.clone(), n, Role::Data, How::You);
            }
        }
        let mut spots: Vec<(String, Found)> = self.spots.into_iter().collect();
        // A folder comes right before everything inside it.
        spots.sort_by(|a, b| a.0.split('\\').cmp(b.0.split('\\')));
        let size = |f: &Found| {
            let d = &self.scans[f.at.0].1.dirs[f.at.1 as usize];
            (d.total_bytes, d.newest)
        };
        let mut apps: Vec<App> = self
            .owners
            .iter()
            .map(|o| App {
                name: o.name.clone(),
                maker: o.maker.clone(),
                kind: o.kind,
                parts: o.parts.clone(),
                items: o.items.clone(),
                icons: o.icons.clone(),
                spots: Vec::new(),
                bytes: 0,
                newest: 0,
            })
            .collect();
        let mut left: Vec<u64> = spots.iter().map(|s| size(&s.1).0).collect();
        let mut above: Vec<usize> = Vec::new();
        let mut skip = vec![false; spots.len()];
        for i in 0..spots.len() {
            while above
                .last()
                .is_some_and(|&a| !within(&spots[i].0, &spots[a].0))
            {
                above.pop();
            }
            if let Some(&a) = above.last() {
                let same =
                    spots[a].1.owner == spots[i].1.owner && spots[a].1.role == spots[i].1.role;
                if same && spots[i].1.how != How::You {
                    skip[i] = true;
                    continue;
                }
                // Counted for whoever owns the inner folder, and only there.
                left[a] = left[a].saturating_sub(left[i]);
            }
            above.push(i);
        }
        for (i, (_, f)) in spots.into_iter().enumerate() {
            if skip[i] {
                continue;
            }
            let newest = {
                let d = &self.scans[f.at.0].1.dirs[f.at.1 as usize];
                d.newest
            };
            let app = &mut apps[f.owner];
            app.bytes += left[i];
            app.newest = app.newest.max(newest);
            app.spots.push(Spot {
                path: f.path,
                bytes: left[i],
                role: f.role,
                how: f.how,
                own: f.own,
                newest,
            });
        }
        apps.retain(|a| a.bytes > 0);
        for a in &mut apps {
            a.spots.sort_by_key(|s| std::cmp::Reverse(s.bytes));
            a.icons.truncate(6);
            // Failing those, its own folder may hold a program of the same name.
            let own = a.spots.iter().filter(|s| s.role == Role::Program);
            a.icons.extend(own.take(3).map(|s| s.path.clone()));
        }
        apps.sort_by_key(|a| std::cmp::Reverse(a.bytes));
        apps
    }
}

fn is_guid(id: &str) -> bool {
    id.len() == 36 && id.matches('-').count() == 4
}

/// How to show a folder that matched nothing: `.zepp` as `zepp`, and
/// `com.someone.Cool-App-updater` as `Cool-App`.
fn shown(name: &str) -> String {
    let mut n = name.trim_start_matches(['.', '@']);
    for end in ["-updater", "_updater", " updater"] {
        n = n.strip_suffix(end).unwrap_or(n);
    }
    let parts: Vec<&str> = n.split('.').collect();
    if parts.len() >= 3 && parts[0].len() <= 4 && parts[0].chars().all(|c| c.is_ascii_lowercase()) {
        let last = parts.iter().rev().find(|p| useful(&key(p)));
        n = last.unwrap_or(&n);
    }
    if n.is_empty() {
        name.to_string()
    } else {
        n.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_versions_but_not_meaning() {
        for (from, to) in [
            ("Plex Media Server 1.43.5.11079 (x64)", "Plex Media Server"),
            ("7-Zip 26.00 (x64)", "7-Zip"),
            ("Cyberpunk 2077", "Cyberpunk 2077"),
            ("Git LFS version 3.7.1", "Git LFS"),
            (
                "Microsoft 365 Apps for enterprise - en-us",
                "Microsoft 365 Apps for enterprise",
            ),
            ("Intel(R) Serial IO", "Intel Serial IO"),
            ("2.2.8", "2.2.8"),
            (".NET", ".NET"),
        ] {
            assert_eq!(plain_name(from), to);
        }
        for (from, to) in [
            ("Docker Inc.", "docker"),
            ("NVIDIA Corporation", "nvidia"),
            ("Balena Ltd. <hello@balena.io>", "balena"),
            ("Intel(R) Corporation", "intel"),
            ("The Foundation", "thefoundation"),
            ("", ""),
        ] {
            assert_eq!(maker_key(from), to);
        }
    }

    #[test]
    fn folders_know_what_they_stand_for() {
        let first = |n: &str| folder_keys(n).into_iter().next().unwrap_or_default();
        assert_eq!(first("ai.opencode.desktop"), "opencode");
        assert_eq!(first("com.pabloleban.IdleSlayer"), "idleslayer");
        assert!(folder_keys("obsidian-updater").contains(&"obsidian".into()));
        assert!(folder_keys("Arduino15").contains(&"arduino".into()));
        assert!(folder_keys("Launcher").is_empty() && folder_keys("2024").is_empty());
        assert_eq!(shown("xyz.chatboxapp.app-updater"), "chatboxapp");
        assert_eq!(shown(".zepp"), "zepp");
        assert_eq!(shown("uTorrent.WebView2"), "uTorrent.WebView2");
    }
}
