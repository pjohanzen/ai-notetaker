//! Pure schedule logic deciding when each upcoming meeting brief is due.

use std::collections::HashMap;

use chrono::{DateTime, TimeDelta, Utc};

use crate::contracts::{BRIEF_LEAD_MINUTES, CalendarEvent};

/// Keep announced entries briefly past their due window to guard against small clock
/// adjustments, then drop them so the map stays small.
const PRUNE_AFTER_START: TimeDelta = TimeDelta::hours(1);

/// Decides when each brief is due. Pure: the caller supplies the time.
#[derive(Default)]
pub struct BriefSchedule {
    events: Vec<CalendarEvent>,
    /// Keyed by `(event.id, event.starts_at)` so moving an event re-announces it.
    announced: HashMap<(String, String), DateTime<Utc>>,
}

impl BriefSchedule {
    /// Replaces the known events. One already announced is not announced again unless its
    /// start time moved.
    pub fn set_events(&mut self, events: Vec<CalendarEvent>) {
        self.events = events;
    }

    pub fn events(&self) -> &[CalendarEvent] {
        &self.events
    }

    /// Events starting within `BRIEF_LEAD_MINUTES`, or started less than that long ago, that
    /// have not been announced. Marks them announced.
    pub fn take_due(&mut self, now: DateTime<Utc>) -> Vec<CalendarEvent> {
        let lead = TimeDelta::minutes(BRIEF_LEAD_MINUTES);
        self.announced
            .retain(|_, start| *start + PRUNE_AFTER_START > now);

        let mut due = Vec::new();
        for event in &self.events {
            let Some(start) = parse_start(&event.starts_at) else {
                continue;
            };
            if now < start - lead || now >= start + lead {
                continue;
            }
            let key = (event.id.clone(), event.starts_at.clone());
            if self.announced.contains_key(&key) {
                continue;
            }
            self.announced.insert(key, start);
            due.push(event.clone());
        }
        due
    }

    /// When `take_due` will next have something.
    pub fn next_due(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let lead = TimeDelta::minutes(BRIEF_LEAD_MINUTES);
        let mut earliest: Option<DateTime<Utc>> = None;

        for event in &self.events {
            let Some(start) = parse_start(&event.starts_at) else {
                continue;
            };
            if now >= start + lead {
                continue;
            }
            let key = (event.id.clone(), event.starts_at.clone());
            if self.announced.contains_key(&key) {
                continue;
            }
            let due_at = if now >= start - lead {
                now
            } else {
                start - lead
            };
            earliest = Some(match earliest {
                Some(current) => current.min(due_at),
                None => due_at,
            });
        }
        earliest
    }
}

fn parse_start(starts_at: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(starts_at)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn event(id: &str, starts_at: &str, ends_at: &str) -> CalendarEvent {
        CalendarEvent {
            id: id.into(),
            series_id: None,
            title: "Standup".into(),
            starts_at: starts_at.into(),
            ends_at: ends_at.into(),
            calendar_name: "Work".into(),
            attendees: Vec::new(),
            join_service: None,
            join_url: None,
            notes: None,
        }
    }

    #[test]
    fn timing_window_and_no_repeats() {
        let mut schedule = BriefSchedule::default();
        let ev = event("e1", "2026-06-01T10:00:00Z", "2026-06-01T10:30:00Z");
        schedule.set_events(vec![ev.clone()]);

        // Just before lead window.
        let before = dt("2026-06-01T09:54:59Z");
        assert!(schedule.take_due(before).is_empty());
        assert_eq!(schedule.next_due(before), Some(dt("2026-06-01T09:55:00Z")));

        // Exactly at lead start.
        let at_lead = dt("2026-06-01T09:55:00Z");
        assert_eq!(schedule.next_due(at_lead), Some(at_lead));
        let due = schedule.take_due(at_lead);
        assert_eq!(due, vec![ev.clone()]);

        // Repeated calls and event refreshes do not announce again.
        assert!(schedule.take_due(dt("2026-06-01T09:58:00Z")).is_empty());
        schedule.set_events(vec![ev]);
        assert!(schedule.take_due(dt("2026-06-01T10:02:00Z")).is_empty());
        assert_eq!(schedule.next_due(dt("2026-06-01T10:02:00Z")), None);
    }

    #[test]
    fn moved_event_is_announced_again() {
        let mut schedule = BriefSchedule::default();
        schedule.set_events(vec![event(
            "e1",
            "2026-06-01T10:00:00Z",
            "2026-06-01T10:30:00Z",
        )]);
        assert_eq!(schedule.take_due(dt("2026-06-01T09:56:00Z")).len(), 1);

        let moved = event("e1", "2026-06-01T11:00:00Z", "2026-06-01T11:30:00Z");
        schedule.set_events(vec![moved.clone()]);
        assert_eq!(
            schedule.next_due(dt("2026-06-01T10:00:00Z")),
            Some(dt("2026-06-01T10:55:00Z"))
        );
        assert_eq!(schedule.take_due(dt("2026-06-01T10:55:00Z")), vec![moved]);
    }

    #[test]
    fn wake_after_sleep_announces_within_grace_and_skips_stale() {
        let mut schedule = BriefSchedule::default();
        let recent = event("recent", "2026-06-01T10:00:00Z", "2026-06-01T10:30:00Z");
        let stale = event("stale", "2026-06-01T09:55:00Z", "2026-06-01T10:25:00Z");
        schedule.set_events(vec![stale, recent.clone()]);

        // At 10:04:59, `recent` started <5 min ago (due), `stale` started >5 min ago (skipped).
        let due = schedule.take_due(dt("2026-06-01T10:04:59Z"));
        assert_eq!(due, vec![recent]);

        // At 10:05:00, nothing left.
        assert!(schedule.take_due(dt("2026-06-01T10:05:00Z")).is_empty());
    }

    #[test]
    fn announced_entries_are_pruned_once_old() {
        let mut schedule = BriefSchedule::default();
        schedule.set_events(vec![event(
            "old",
            "2026-06-01T10:00:00Z",
            "2026-06-01T10:30:00Z",
        )]);
        assert_eq!(schedule.take_due(dt("2026-06-01T09:56:00Z")).len(), 1);
        assert_eq!(schedule.announced.len(), 1);

        // Over an hour past start, the old entry is forgotten.
        assert!(schedule.take_due(dt("2026-06-01T11:01:00Z")).is_empty());
        assert!(schedule.announced.is_empty());
    }
}
