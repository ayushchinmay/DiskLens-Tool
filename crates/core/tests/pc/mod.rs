//! A pretend PC for tests: throwaway folders that stand for the usual places.
#![allow(dead_code)]

use disklens_core::apps::{apps, Answers, App};
use disklens_core::installed::Installed;
use disklens_core::places::Places;
use disklens_core::{scan, Progress, ScanOptions, Tree};
use std::fs;
use std::path::{Path, PathBuf};

pub struct Pc {
    pub dir: PathBuf,
    pub places: Places,
    pub installed: Vec<Installed>,
}

impl Pc {
    pub fn new(name: &str) -> Self {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .unwrap()
            .join("test-worlds")
            .join(format!("apps-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let at = |rel: &str| {
            let p = dir.join(rel);
            fs::create_dir_all(&p).unwrap();
            p.to_str().unwrap().to_string()
        };
        let places = Places {
            home: at("home"),
            local: at("home\\AppData\\Local"),
            roaming: at("home\\AppData\\Roaming"),
            program_data: at("ProgramData"),
            windows: at("Windows"),
            documents: at("home\\Documents"),
            saved_games: at("home\\Saved Games"),
            programs: vec![at("Program Files")],
            temp: at("home\\AppData\\Local\\Temp"),
            shortcuts: vec![at("home\\Start Menu\\Programs"), at("home\\Desktop")],
            ..Default::default()
        };
        Pc {
            dir,
            places,
            installed: Vec::new(),
        }
    }
    pub fn path(&self, rel: &str) -> String {
        self.dir.join(rel).to_str().unwrap().to_string()
    }
    /// A folder with one file of `kb` kilobytes. Disks hand out space in 4 KB
    /// steps, so only whole steps give the same size everywhere.
    pub fn folder(&self, rel: &str, kb: usize) {
        assert_eq!(kb % 4, 0);
        let d = self.dir.join(rel);
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("x.bin"), vec![7u8; kb * 1024]).unwrap();
    }
    pub fn install(&mut self, name: &str, maker: &str, folder: &str) {
        let folders = if folder.is_empty() {
            vec![]
        } else if folder.contains(':') {
            vec![folder.to_string()]
        } else {
            vec![self.path(folder)]
        };
        self.installed.push(Installed {
            name: name.into(),
            maker: maker.into(),
            folders,
            ..Default::default()
        });
    }
    pub fn scan(&self) -> (String, Tree) {
        let only = self.dir.to_str().unwrap();
        let root = format!("{}\\", &only[..2]);
        let t = scan(only, &ScanOptions::default(), &Progress::default()).unwrap();
        (root.clone(), t.hang_below(&root, only))
    }
    pub fn apps(&self, answers: &Answers) -> Vec<App> {
        let (root, tree) = self.scan();
        let all = apps(&[(&root, &tree)], &self.places, &self.installed, answers);
        // Whatever the matching does, no byte may be counted twice.
        let sum: u64 = all.iter().map(|a| a.bytes).sum();
        assert!(sum <= tree.dirs[0].total_bytes);
        for a in &all {
            assert_eq!(a.bytes, a.spots.iter().map(|s| s.bytes).sum::<u64>());
        }
        all
    }
}
impl Drop for Pc {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

pub fn get<'a>(all: &'a [App], name: &str) -> &'a App {
    let names: Vec<_> = all.iter().map(|a| &a.name).collect();
    all.iter()
        .find(|a| a.name == name)
        .unwrap_or_else(|| panic!("no {name} in {names:?}"))
}
pub fn leaves(a: &App) -> Vec<&str> {
    let mut v: Vec<&str> = a
        .spots
        .iter()
        .map(|s| s.path.rsplit('\\').next().unwrap())
        .collect();
    v.sort();
    v
}
pub const KB: u64 = 1024;
