//! What an app that is gone left in the registry. Leaving it there does no harm,
//! so anything that could still be of use to another app isn't even listed.

use crate::apps::{its_own, key, maker_key, names_of};
use crate::installed::{program_in, Installed};
use crate::places::{within, Places};
use crate::registry::{read, Hive, Key, Note, SOFTWARE};
use crate::win;
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// What it kept there for itself.
    Settings,
    /// Notes that lead to a program which is no longer there.
    Links,
    /// Either of these, for everyone on this PC. Only for looking at.
    Everyone,
}

#[derive(Clone, Debug)]
pub struct Trace {
    pub what: What,
    pub notes: Vec<Note>,
}

/// Looks for what `gone` left, with `still` being everything installed now.
pub fn find(gone: &Installed, still: &[Installed], places: &Places) -> Vec<Trace> {
    let mine = Search::new(SOFTWARE, gone, still, places);
    let mut all = mine.in_user();
    let everyone = [Hive::All, Hive::Old].into_iter().flat_map(|hive| {
        let mut notes = mine.settings(hive);
        notes.extend(mine.links(hive, &notes));
        notes
    });
    all.push(Trace {
        what: What::Everyone,
        notes: everyone.collect(),
    });
    all.retain(|t| !t.notes.is_empty());
    all
}

/// The same for this user only, in a corner of the registry made for a test.
pub fn find_in(base: &str, gone: &Installed, still: &[Installed], places: &Places) -> Vec<Trace> {
    let mut all = Search::new(base, gone, still, places).in_user();
    all.retain(|t| !t.notes.is_empty());
    all
}

/// Windows' own, or shared by many.
const NOBODYS: &[&str] = &[
    "appdatalow",
    "classes",
    "clients",
    "khronos",
    "licenses",
    "microsoft",
    "odbc",
    "policies",
    "registeredapplications",
    "windows",
    "wow6432node",
];

struct Search<'a> {
    base: &'a str,
    gone: &'a Installed,
    places: &'a Places,
    /// What the app calls itself.
    names: Vec<String>,
    /// What everything that is still installed goes by, and its makers.
    taken: HashSet<String>,
    /// Where it was.
    was: Vec<String>,
    /// Where others are, in lower case.
    others: Vec<String>,
}

impl<'a> Search<'a> {
    fn new(base: &'a str, gone: &'a Installed, still: &'a [Installed], places: &'a Places) -> Self {
        // A program file can be called anything, such as `launcher`.
        let by_name = Installed {
            also: Vec::new(),
            ..gone.clone()
        };
        let mut names = names_of(&by_name);
        names.push(key(&gone.name));
        names.retain(|n| n.chars().count() >= 3 && !NOBODYS.contains(&n.as_str()));
        let own = |a: &Installed| -> Vec<String> {
            a.folders
                .iter()
                .filter_map(|f| its_own(f, places))
                .collect()
        };
        let others = still.iter().flat_map(&own).map(|f| f.to_lowercase());
        let others: Vec<String> = others.collect();
        let mut was = own(gone);
        was.retain(|w| !others.iter().any(|o| within(o, w) || within(w, o)));
        let by = |i: &Installed| {
            let maker = [maker_key(&i.maker), key(&i.maker)];
            names_of(i).into_iter().chain(maker)
        };
        Search {
            base,
            gone,
            taken: still.iter().flat_map(by).collect(),
            places,
            names,
            was,
            others,
        }
    }

    fn in_user(&self) -> Vec<Trace> {
        let settings = self.settings(Hive::User);
        let links = self.links(Hive::User, &settings);
        let (a, b) = (What::Settings, What::Links);
        [(a, settings), (b, links)]
            .map(|(what, notes)| Trace { what, notes })
            .into()
    }

    fn at(&self, path: &str) -> String {
        format!("{}\\{path}", self.base)
    }

    // ---- settings: `Software\App` or `Software\Maker\App` ----

    fn settings(&self, hive: Hive) -> Vec<Note> {
        let maker = [maker_key(&self.gone.maker), key(&self.gone.maker)];
        // Steam and Epic don't say who made a game.
        let any = self.gone.maker.is_empty();
        let mut out = Vec::new();
        let Some(top) = Key::open(hive, self.base) else {
            return out;
        };
        for name in top.children() {
            let (k, path) = (key(&name), self.at(&name));
            if k.is_empty() || NOBODYS.contains(&k.as_str()) {
                continue;
            }
            if self.is_mine(&k) {
                out.extend(self.unused(hive, path));
            } else if maker.contains(&k) || any {
                let Some(shelf) = top.child(&name) else {
                    continue;
                };
                let all = shelf.children();
                // A short name proves little under a name we don't know.
                let long = |c: &str| !any || c.len() >= 5;
                let mine = all
                    .iter()
                    .filter(|c| self.is_mine(&key(c)) && long(&key(c)));
                let inner: Vec<Note> = mine
                    .filter_map(|c| self.unused(hive, format!("{path}\\{c}")))
                    .collect();
                // Nothing else of this maker's in there.
                let whole = !inner.is_empty()
                    && inner.len() == all.len()
                    && shelf.values().is_some_and(|v| v.is_empty())
                    && !self.taken.contains(&k);
                match whole {
                    true => out.push(note(hive, path, None)),
                    false => out.extend(inner),
                }
            }
        }
        out
    }

    fn is_mine(&self, k: &String) -> bool {
        self.names.contains(k) && !self.taken.contains(k)
    }

    /// The key at `path`, unless something in it leads to an app that is there.
    fn unused(&self, hive: Hive, path: String) -> Option<Note> {
        let n = note(hive, path, None);
        let all = read(&n).ok()?;
        let texts = all.iter().flat_map(|(_, v)| v).filter_map(|v| v.text());
        let used = texts.into_iter().any(|t| {
            let (low, program) = (t.to_lowercase(), program_in(&t));
            // A copy that was never installed may use these settings too.
            let elsewhere = !within(&program, &self.places.windows)
                && !self.was.iter().any(|w| within(&program, w))
                && std::path::Path::new(&program).is_file();
            elsewhere || self.others.iter().any(|o| low.contains(o))
        });
        (!used).then_some(n)
    }

    // ---- links to a program that is no longer there ----

    /// Leaves out what is in `settings` already.
    fn links(&self, hive: Hive, settings: &[Note]) -> Vec<Note> {
        const WINDOWS: &str = "Microsoft\\Windows\\CurrentVersion";
        let mut out = Vec::new();
        if self.was.is_empty() {
            return out;
        }
        let open = |path: &str| Key::open(hive, &self.at(path));
        let here = |path: String, value: Option<&str>| note(hive, self.at(&path), value);

        for run in ["Run", "RunOnce"] {
            let path = format!("{WINDOWS}\\{run}");
            let Some(k) = open(&path) else { continue };
            for v in k.values().unwrap_or_default() {
                if !self.is_dead(&k.text(&v.name)) {
                    continue;
                }
                out.push(here(path.clone(), Some(&v.name)));
                // Whether Task Manager lets it start.
                let also = format!("{WINDOWS}\\Explorer\\StartupApproved\\{run}");
                if open(&also).is_some_and(|k| k.value(&v.name).is_some()) {
                    out.push(here(also, Some(&v.name)));
                }
            }
        }

        // Each of these has one key per app, or per kind of file it opens.
        let opens = "shell\\open\\command";
        let mut shelves = vec![
            (format!("{WINDOWS}\\App Paths"), &[""][..]),
            (
                "Clients\\StartMenuInternet".into(),
                &["shell\\open\\command"],
            ),
        ];
        // Everyone's are far too many to look through for nothing.
        if hive == Hive::User {
            let parts: &[&str] = &["InprocServer32", "LocalServer32"];
            shelves.extend([
                ("Classes".into(), std::slice::from_ref(&opens)),
                ("Classes\\Applications".into(), std::slice::from_ref(&opens)),
                ("Classes\\CLSID".into(), parts),
                ("Classes\\Wow6432Node\\CLSID".into(), parts),
            ]);
        }
        for (path, where_to) in shelves {
            let Some(shelf) = open(&path) else { continue };
            for name in shelf.children() {
                let to = |inner: &&str| shelf.child(&format!("{name}\\{inner}"));
                let mut all = where_to.iter().filter_map(to);
                // Kinds of files, such as `.txt`, are everybody's.
                if !name.starts_with('.') && all.any(|k| self.is_dead(&k.text(""))) {
                    out.push(here(format!("{path}\\{name}"), None));
                }
            }
        }

        // Some keep a note of where they are under a long number.
        if let Some(top) = Key::open(hive, self.base) {
            for name in top.children() {
                let at = top
                    .child(&name)
                    .map_or(String::new(), |k| k.text("InstallLocation"));
                let mine = self.was.iter().any(|w| within(&at, w));
                if mine && !self.taken.contains(&key(&name)) {
                    out.extend(self.unused(hive, self.at(&name)));
                }
            }
        }

        // `App = Software\App\Capabilities`
        let list = "RegisteredApplications";
        for v in open(list).and_then(|k| k.values()).unwrap_or_default() {
            let to = v.text().unwrap_or_default();
            let inner = to
                .get(..SOFTWARE.len() + 1)
                .filter(|t| t.trim_end_matches('\\').eq_ignore_ascii_case(SOFTWARE));
            let full = inner.map(|i| self.at(&to[i.len()..]));
            if full.is_some_and(|f| settings.iter().any(|s| within(&f, &s.key))) {
                out.push(here(list.into(), Some(&v.name)));
            }
        }
        out.retain(|n| !settings.iter().any(|s| within(&n.key, &s.key)));
        out
    }

    /// Whether this starts a program that went with the app.
    fn is_dead(&self, command: &str) -> bool {
        let program = program_in(command);
        self.was.iter().any(|w| within(&program, w))
            && win::look(&win::wide(&program)).err() == Some(win::OpenError::Gone)
    }
}

fn note(hive: Hive, key: String, value: Option<&str>) -> Note {
    Note {
        hive,
        key,
        value: value.map(Into::into),
    }
}
