//! When a file has stopped changing. Pure: the caller says what it saw and when.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use super::records::Stamp;

/// Since when each file has had its current size and modification time.
#[derive(Default)]
pub(crate) struct Tracker {
    files: HashMap<String, (Stamp, Instant)>,
}

impl Tracker {
    /// Takes in one look at the folder. A file that is not in it is forgotten.
    pub(crate) fn look<'a>(
        &mut self,
        files: impl IntoIterator<Item = (&'a str, Stamp)>,
        now: Instant,
    ) {
        let mut before = std::mem::take(&mut self.files);
        for (name, stamp) in files {
            let since = match before.remove(name) {
                Some((old, since)) if old == stamp => since,
                _ => now,
            };
            self.files.insert(name.to_owned(), (stamp, since));
        }
    }

    pub(crate) fn is_ready(&self, name: &str, stable: Duration, now: Instant) -> bool {
        self.files
            .get(name)
            .is_some_and(|(_, since)| now.saturating_duration_since(*since) >= stable)
    }

    /// When the next file that is still changing could be ready.
    pub(crate) fn next_ready(&self, stable: Duration, now: Instant) -> Option<Instant> {
        self.files
            .values()
            .map(|(_, since)| *since + stable)
            .filter(|due| *due > now)
            .min()
    }

    /// Waits the whole stretch again for a file that changed while it was read.
    pub(crate) fn restart(&mut self, name: &str, now: Instant) {
        if let Some((_, since)) = self.files.get_mut(name) {
            *since = now;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STABLE: Duration = Duration::from_secs(4);

    fn stamp(size: u64, modified_ms: i64) -> Stamp {
        Stamp { size, modified_ms }
    }

    #[test]
    fn a_copy_in_parts_is_ready_only_after_the_last_part() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut tracker = Tracker::default();
        tracker.look([("a.m4a", stamp(10, 1))], at(0));
        assert!(!tracker.is_ready("a.m4a", STABLE, at(3)));
        // More arrives, then only the time changes.
        tracker.look([("a.m4a", stamp(20, 2))], at(3));
        tracker.look([("a.m4a", stamp(20, 3))], at(6));
        assert!(!tracker.is_ready("a.m4a", STABLE, at(9)));
        assert_eq!(tracker.next_ready(STABLE, at(9)), Some(at(10)));
        tracker.look([("a.m4a", stamp(20, 3))], at(10));
        assert!(tracker.is_ready("a.m4a", STABLE, at(10)));
        assert_eq!(tracker.next_ready(STABLE, at(10)), None);
    }

    #[test]
    fn a_file_that_went_away_starts_over() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut tracker = Tracker::default();
        tracker.look([("a.m4a", stamp(10, 1))], at(0));
        tracker.look([], at(1));
        assert!(!tracker.is_ready("a.m4a", STABLE, at(10)));
        tracker.look([("a.m4a", stamp(10, 1))], at(10));
        assert!(!tracker.is_ready("a.m4a", STABLE, at(11)));
        assert!(tracker.is_ready("a.m4a", STABLE, at(14)));
    }

    #[test]
    fn the_next_deadline_is_the_earliest_and_a_restart_waits_again() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut tracker = Tracker::default();
        tracker.look([("a.m4a", stamp(1, 1))], at(0));
        tracker.look([("a.m4a", stamp(1, 1)), ("b.m4a", stamp(1, 1))], at(2));
        assert_eq!(tracker.next_ready(STABLE, at(2)), Some(at(4)));
        assert_eq!(tracker.next_ready(STABLE, at(5)), Some(at(6)));
        tracker.restart("a.m4a", at(5));
        assert!(!tracker.is_ready("a.m4a", STABLE, at(8)));
        assert!(tracker.is_ready("a.m4a", STABLE, at(9)));
    }
}
