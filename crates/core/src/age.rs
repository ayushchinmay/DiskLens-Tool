//! How long ago the things on a drive arrived there or last changed.
//!
//! The newest file in a folder says little about it: nearly every big folder
//! holds something from today. So a folder is as old as most of what is in it,
//! by size.

use crate::tree::Tree;

const DAY: i64 = 24 * 3600 * 10_000_000;
/// In days: a week, a month, six months and two years. Anything older comes
/// after these.
const ENDS: [i64; 4] = [7, 30, 182, 730];

/// The later of two times, or 0 if neither says anything. A file that claims to
/// be from the future has a wrong date, so that one doesn't count.
pub fn latest(created: i64, modified: i64, now: i64) -> i64 {
    let fits = |t: i64| if t <= now + DAY { t.max(0) } else { 0 };
    fits(created).max(fits(modified))
}

/// 1 for the past week, up to 5 for more than two years ago. 0 is unknown.
pub fn group(time: i64, now: i64) -> u8 {
    if time <= 0 {
        return 0;
    }
    1 + ENDS.partition_point(|days| now - time >= days * DAY) as u8
}

/// What is in a folder and everything below it, by [`group`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ages([u64; ENDS.len() + 1]);

impl Ages {
    fn add(&mut self, group: u8, bytes: u64) {
        if let Some(sum) = (group as usize).checked_sub(1).map(|g| &mut self.0[g]) {
            *sum += bytes;
        }
    }

    /// The first group that, with all newer ones, makes up at least half.
    pub fn most(&self) -> u8 {
        let all: u64 = self.0.iter().sum();
        let mut sum = 0;
        let at = self.0.iter().position(|bytes| {
            sum += bytes;
            sum > 0 && sum >= all - sum
        });
        at.map_or(0, |g| g as u8 + 1)
    }

    /// How much of it is from the past week.
    pub fn week(&self) -> u64 {
        self.0[0]
    }
}

/// The ages of every folder, in the order of [`Tree::dirs`]. Files too small to
/// be listed one by one count as the newest of them in their folder.
pub fn ages(tree: &Tree, now: i64) -> Vec<Ages> {
    let mut all = vec![Ages::default(); tree.dirs.len()];
    let mut small: Vec<u64> = tree.dirs.iter().map(|d| d.own_bytes).collect();
    for f in &tree.files {
        let at = f.parent as usize;
        all[at].add(group(latest(f.created, f.modified, now), now), f.bytes);
        small[at] = small[at].saturating_sub(f.bytes);
    }
    // Children come after parents, so one backwards pass adds everything.
    for (i, d) in tree.dirs.iter().enumerate().rev() {
        all[i].add(group(latest(0, d.own_newest, now), now), small[i]);
        if i > 0 {
            let Ages(below) = all[i];
            let up = &mut all[d.parent as usize].0;
            up.iter_mut().zip(below).for_each(|(sum, b)| *sum += b);
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{BigFile, Dir, Name, NO_PARENT};

    const NOW: i64 = 134_000_000 * 1_000_000_000;
    const fn ago(days: i64) -> i64 {
        NOW - days * DAY
    }

    #[test]
    fn groups_start_and_end_where_they_say() {
        let of = |days| group(ago(days), NOW);
        assert_eq!([of(0), of(6), of(7), of(29), of(30)], [1, 1, 2, 2, 3]);
        assert_eq!([of(181), of(182), of(729), of(730)], [3, 4, 4, 5]);
        assert_eq!([of(9000), of(-1)], [5, 1]);
        assert_eq!([group(0, NOW), group(-5, NOW)], [0, 0]);
    }

    #[test]
    fn the_later_time_counts_unless_it_is_impossible() {
        assert_eq!(latest(ago(9), ago(400), NOW), ago(9));
        assert_eq!(latest(ago(400), ago(9), NOW), ago(9));
        assert_eq!(latest(0, ago(9), NOW), ago(9));
        assert_eq!(latest(ago(9), ago(-5000), NOW), ago(9));
        assert_eq!(latest(0, ago(-5000), NOW), 0);
        assert_eq!(latest(0, 0, NOW), 0);
    }

    #[test]
    fn a_folder_is_as_old_as_most_of_it() {
        let dir = |parent, own_bytes, newest| Dir {
            parent,
            own_bytes,
            own_newest: newest,
            ..Dir::default()
        };
        let file = |parent, bytes, created, modified| BigFile {
            id: 0,
            name: Name::default(),
            parent,
            bytes,
            created,
            modified,
        };
        // 0 holds 1 and 2, and 2 holds 3.
        let dirs = vec![
            dir(NO_PARENT, 10, ago(0)),
            dir(0, 1000, ago(0)),
            dir(0, 300, ago(900)),
            dir(2, 400, ago(0)),
        ];
        let files = vec![
            file(1, 900, ago(1000), ago(2000)),
            // Copied here last week, though made long ago.
            file(3, 400, ago(3), ago(3000)),
        ];
        let tree = Tree::new(vec![], dirs, files, vec![], Default::default());
        let all = ages(&tree, NOW);
        // Something in 1 is from today, and it is still old.
        assert_eq!((all[1].most(), all[1].week()), (5, 100));
        assert_eq!((all[3].most(), all[3].week()), (1, 400));
        // Exactly the whole of 3, and nothing else, is new in 2.
        assert_eq!((all[2].most(), all[2].week()), (1, 400));
        assert_eq!((all[0].most(), all[0].week()), (5, 510));
        let sums: Vec<u64> = all.iter().map(|a| a.0.iter().sum()).collect();
        let totals: Vec<u64> = tree.dirs.iter().map(|d| d.total_bytes).collect();
        assert_eq!(sums, totals);
    }

    #[test]
    fn nothing_known_is_no_group() {
        assert_eq!(Ages::default().most(), 0);
        assert_eq!(Ages([0, 0, 0, 0, 7]).most(), 5);
        // Half and half leans to the newer side.
        assert_eq!(Ages([0, 5, 0, 5, 0]).most(), 2);
        assert_eq!(Ages([0, 4, 0, 5, 0]).most(), 4);
    }
}
