//! Scanning, saved index and history for DiskLens. Everything here only reads
//! the drives, except [`recycle`], which moves things to the Recycle Bin.
//! [`registry`] can take out what an app noted there, with a backup.

pub mod age;
pub mod apps;
pub mod changes;
pub mod clean;
pub mod copies;
pub mod explain;
pub mod history;
pub mod icon;
pub mod index;
pub mod installed;
pub mod journal;
pub mod kinds;
pub mod picker;
pub mod places;
pub mod recycle;
pub mod registry;
pub mod scan;
pub mod shortcut;
pub mod table;
pub mod traces;
pub mod tree;
pub mod uninstall;
pub mod volume;
pub mod win;

pub use scan::{list_folder, refresh, scan, Entry, Progress, RefreshError, ScanError, ScanOptions};
pub use tree::{DirId, Tree};
pub use volume::{list_volumes, Volume};
