//! One snapshot of folder sizes per scan. The timeline will be drawn from
//! these, so they are kept from the very first scan. Full scans are all kept.
//! Quick refreshes come much more often, so those are thinned out with age.
//! Between scans it also notes how much space is in use, for the graph.

use crate::index::ScanInfo;
use crate::tree::Tree;
use rusqlite::{params, Connection, Result};
use std::path::Path;

/// Folders smaller than this are left out of snapshots to keep them small.
pub const WORTH_KEEPING: u64 = 10 * 1024 * 1024;

pub struct History(Connection);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub id: i64,
    pub taken_at: i64,
    pub used: u64,
    pub scanned: u64,
    /// From a refresh, not a full scan.
    pub quick: bool,
}

/// Space in use is noted when it moved this much, and otherwise every hour.
pub const WORTH_NOTING: u64 = 50 * 1024 * 1024;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// How far apart to keep refreshes of this age, in seconds.
fn apart(age: i64) -> i64 {
    match age {
        _ if age < 2 * DAY => HOUR,
        _ if age < 60 * DAY => DAY * 9 / 10,
        _ => DAY * 13 / 2,
    }
}

impl History {
    pub fn open(path: &Path) -> Result<Self> {
        let c = Connection::open(path)?;
        c.busy_timeout(std::time::Duration::from_secs(10))?;
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "foreign_keys", "ON")?;
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS snapshot(
               id INTEGER PRIMARY KEY, volume TEXT NOT NULL, taken_at INTEGER NOT NULL,
               used INTEGER NOT NULL, scanned INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS snapshot_time ON snapshot(volume, taken_at);
             CREATE TABLE IF NOT EXISTS folder(
               id INTEGER PRIMARY KEY, volume TEXT NOT NULL, path TEXT NOT NULL,
               UNIQUE(volume, path));
             CREATE TABLE IF NOT EXISTS size(
               snapshot INTEGER NOT NULL REFERENCES snapshot(id) ON DELETE CASCADE,
               folder INTEGER NOT NULL REFERENCES folder(id),
               bytes INTEGER NOT NULL,
               PRIMARY KEY(snapshot, folder)) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS used(
               volume TEXT NOT NULL, at INTEGER NOT NULL, bytes INTEGER NOT NULL,
               PRIMARY KEY(volume, at)) WITHOUT ROWID;",
        )?;
        // Added later, so a database from before then lacks it.
        let has = "SELECT 1 FROM pragma_table_info('snapshot') WHERE name = 'quick'";
        if !c.prepare(has)?.exists([])? {
            c.execute_batch("ALTER TABLE snapshot ADD COLUMN quick INTEGER NOT NULL DEFAULT 0")?;
        }
        Ok(History(c))
    }

    /// Records a finished scan. Either all of it is saved or none of it.
    pub fn record(&mut self, info: &ScanInfo, tree: &Tree) -> Result<i64> {
        let tx = self.0.transaction()?;
        tx.execute(
            "INSERT INTO snapshot(volume, taken_at, used, scanned, quick)
             VALUES(?1, ?2, ?3, ?4, ?5)",
            params![
                info.volume_id,
                info.scanned_at,
                info.used as i64,
                tree.dirs[0].total_bytes as i64,
                info.full_at != info.scanned_at
            ],
        )?;
        let id = tx.last_insert_rowid();
        {
            let mut add = tx.prepare(
                "INSERT INTO folder(volume, path) VALUES(?1, ?2)
                 ON CONFLICT(volume, path) DO UPDATE SET path = path RETURNING id",
            )?;
            let mut size = tx.prepare(
                "INSERT OR REPLACE INTO size(snapshot, folder, bytes) VALUES(?1, ?2, ?3)",
            )?;
            // Paths are stored below the root, so a new drive letter is fine.
            let mut stack = vec![(0u32, String::new())];
            while let Some((dir, path)) = stack.pop() {
                let d = &tree.dirs[dir as usize];
                let folder: i64 = add.query_row(params![info.volume_id, path], |r| r.get(0))?;
                size.execute(params![id, folder, d.total_bytes as i64])?;
                // Children are sorted biggest first.
                for &c in tree.child_dirs(dir) {
                    let child = &tree.dirs[c as usize];
                    if child.total_bytes < WORTH_KEEPING {
                        break;
                    }
                    stack.push((c, format!("{path}\\{}", tree.name_text(child.name))));
                }
            }
        }
        tx.commit()?;
        Ok(id)
    }

    /// Drops refreshes that came soon after another snapshot. The first and
    /// the latest always stay, and so does every full scan.
    pub fn thin(&mut self, volume: &str, now: i64) -> Result<()> {
        let all = self.snapshots(volume)?;
        let tx = self.0.transaction()?;
        let mut before = i64::MIN / 2;
        for (n, s) in all.iter().enumerate() {
            let soon = s.taken_at - before < apart(now - s.taken_at);
            if s.quick && soon && n + 1 < all.len() {
                tx.execute("DELETE FROM snapshot WHERE id = ?1", [s.id])?;
            } else {
                before = s.taken_at;
            }
        }
        tx.commit()
    }

    /// Snapshots of one drive, oldest first.
    pub fn snapshots(&self, volume: &str) -> Result<Vec<Snapshot>> {
        self.0
            .prepare(
                "SELECT id, taken_at, used, scanned, quick FROM snapshot
                 WHERE volume = ?1 ORDER BY taken_at, id",
            )?
            .query_map([volume], |r| {
                Ok(Snapshot {
                    id: r.get(0)?,
                    taken_at: r.get(1)?,
                    used: r.get::<_, i64>(2)? as u64,
                    scanned: r.get::<_, i64>(3)? as u64,
                    quick: r.get(4)?,
                })
            })?
            .collect()
    }

    /// Notes how much is in use on a drive right now.
    pub fn note(&self, volume: &str, at: i64, used: u64) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO used(volume, at, bytes) VALUES(?1, ?2, ?3)",
            params![volume, at, used as i64],
        )?;
        Ok(())
    }

    /// How much was in use over time, oldest first, from notes and scans.
    pub fn used(&self, volume: &str) -> Result<Vec<(i64, u64)>> {
        self.0
            .prepare(
                "SELECT at, bytes FROM used WHERE volume = ?1
                 UNION SELECT taken_at, used FROM snapshot WHERE volume = ?1 ORDER BY 1",
            )?
            .query_map([volume], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?
            .collect()
    }

    /// Keeps the last note of each hour once they are 2 days old, and of each
    /// day once they are 60 days old.
    pub fn thin_notes(&self, now: i64) -> Result<()> {
        for (age, step) in [(2 * DAY, HOUR), (60 * DAY, DAY)] {
            self.0.execute(
                "DELETE FROM used WHERE at < ?1 AND EXISTS(
                   SELECT 1 FROM used later WHERE later.volume = used.volume
                   AND later.at > used.at AND later.at < ?1 AND later.at / ?2 = used.at / ?2)",
                params![now - age, step],
            )?;
        }
        Ok(())
    }

    /// Every folder in a snapshot with its size, by its path below the root.
    pub fn sizes(&self, snapshot: i64) -> Result<Vec<(String, u64)>> {
        self.0
            .prepare(
                "SELECT f.path, s.bytes FROM size s JOIN folder f ON f.id = s.folder
                 WHERE s.snapshot = ?1",
            )?
            .query_map([snapshot], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))?
            .collect()
    }

    /// Size of one folder in a snapshot, or `None` if it was absent or small.
    pub fn size(&self, snapshot: i64, path: &str) -> Result<Option<u64>> {
        use rusqlite::OptionalExtension;
        self.0
            .query_row(
                "SELECT s.bytes FROM size s JOIN folder f ON f.id = s.folder
                 WHERE s.snapshot = ?1 AND f.path = ?2",
                params![snapshot, path],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map(|b| b.map(|b| b as u64))
    }
}
