//! Pure per-path debouncer with a quiet window and a maximum wait from the first event.

use std::{
    collections::HashMap,
    path::PathBuf,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy)]
struct PendingPath {
    first_seen: Instant,
    last_seen: Instant,
}

impl PendingPath {
    fn due_at(self, quiet: Duration, max_wait: Duration) -> Instant {
        let quiet_due = self.last_seen + quiet;
        let max_due = self.first_seen + max_wait;
        if quiet_due < max_due {
            quiet_due
        } else {
            max_due
        }
    }
}

/// Collects file paths as events arrive and releases each path once it has been quiet for `quiet`
/// or has waited `max_wait` since its first event.
#[derive(Debug)]
pub(crate) struct Debouncer {
    quiet: Duration,
    max_wait: Duration,
    pending: HashMap<PathBuf, PendingPath>,
}

impl Debouncer {
    pub(crate) fn new(quiet: Duration, max_wait: Duration) -> Self {
        Self {
            quiet,
            max_wait,
            pending: HashMap::new(),
        }
    }

    pub(crate) fn push(&mut self, path: PathBuf, now: Instant) {
        self.pending
            .entry(path)
            .and_modify(|entry| entry.last_seen = now)
            .or_insert(PendingPath {
                first_seen: now,
                last_seen: now,
            });
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.pending
            .values()
            .map(|entry| entry.due_at(self.quiet, self.max_wait))
            .min()
    }

    pub(crate) fn take_due(&mut self, now: Instant) -> Vec<PathBuf> {
        let quiet = self.quiet;
        let max_wait = self.max_wait;
        let mut due = Vec::new();
        self.pending.retain(|path, entry| {
            if entry.due_at(quiet, max_wait) <= now {
                due.push(path.clone());
                false
            } else {
                true
            }
        });
        due.sort();
        due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_window_and_maximum_wait_across_several_paths() {
        let mut d = Debouncer::new(Duration::from_millis(600), Duration::from_millis(2_000));
        let t0 = Instant::now();
        let a = PathBuf::from("/vault/a.md");
        let b = PathBuf::from("/vault/b.md");

        d.push(a.clone(), t0);
        assert_eq!(d.next_deadline(), Some(t0 + Duration::from_millis(600)));
        assert!(d.take_due(t0 + Duration::from_millis(599)).is_empty());

        // Another event on `a` extends its quiet window; `b` starts later.
        d.push(a.clone(), t0 + Duration::from_millis(400));
        d.push(b.clone(), t0 + Duration::from_millis(500));
        assert_eq!(d.next_deadline(), Some(t0 + Duration::from_millis(1_000)));

        // Keep nudging `a` so only its 2_000 ms max_wait can fire it.
        d.push(a.clone(), t0 + Duration::from_millis(900));
        // `b` is quiet from 500 -> due at 1_100.
        assert_eq!(d.next_deadline(), Some(t0 + Duration::from_millis(1_100)));
        assert_eq!(d.take_due(t0 + Duration::from_millis(1_100)), vec![b]);

        // Continue nudging `a` every 400 ms past 2_000 ms.
        d.push(a.clone(), t0 + Duration::from_millis(1_300));
        d.push(a.clone(), t0 + Duration::from_millis(1_700));
        assert_eq!(d.next_deadline(), Some(t0 + Duration::from_millis(2_000)));
        assert!(d.take_due(t0 + Duration::from_millis(1_999)).is_empty());
        assert_eq!(
            d.take_due(t0 + Duration::from_millis(2_000)),
            vec![a.clone()]
        );
        assert_eq!(d.next_deadline(), None);

        // An event arriving after a flush starts a fresh window; no event is lost.
        d.push(a.clone(), t0 + Duration::from_millis(2_100));
        assert_eq!(d.next_deadline(), Some(t0 + Duration::from_millis(2_700)));
        assert_eq!(d.take_due(t0 + Duration::from_millis(2_700)), vec![a]);
    }
}
