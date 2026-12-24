//! Calendar event correlation for passive meeting detection.

use chrono::{DateTime, TimeDelta, Utc};

use crate::contracts::{CalendarEvent, DETECTION_EVENT_LEAD_MS};

/// All-day blocks (8 hours or longer) are never matched to a microphone detection.
const ALL_DAY_MIN_HOURS: i64 = 8;

/// Picks the best calendar event for a meeting detected at `now`:
/// - started already, or starts within [`DETECTION_EVENT_LEAD_MS`]
/// - has not ended (`ends_at > now`)
/// - shorter than 8 hours (skips all-day blocks)
/// - prefers the latest start time when multiple events qualify
pub fn pick_event(events: &[CalendarEvent], now: DateTime<Utc>) -> Option<CalendarEvent> {
    let lead = TimeDelta::milliseconds(DETECTION_EVENT_LEAD_MS);
    let max_start = now + lead;
    let all_day_cutoff = TimeDelta::hours(ALL_DAY_MIN_HOURS);

    events
        .iter()
        .filter_map(|event| {
            let start = DateTime::parse_from_rfc3339(&event.starts_at)
                .ok()?
                .with_timezone(&Utc);
            let end = DateTime::parse_from_rfc3339(&event.ends_at)
                .ok()?
                .with_timezone(&Utc);
            let duration = end - start;
            if duration <= TimeDelta::zero() || duration >= all_day_cutoff {
                return None;
            }
            if end <= now || start > max_start {
                return None;
            }
            Some((event, start))
        })
        .max_by(|(a_ev, a_start), (b_ev, b_start)| {
            a_start.cmp(b_start).then_with(|| a_ev.id.cmp(&b_ev.id))
        })
        .map(|(event, _)| event.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(
        id: &str,
        start_offset_min: i64,
        duration_min: i64,
        now: DateTime<Utc>,
    ) -> CalendarEvent {
        let start = now + TimeDelta::minutes(start_offset_min);
        let end = start + TimeDelta::minutes(duration_min);
        CalendarEvent {
            id: id.into(),
            series_id: None,
            title: format!("Event {id}"),
            starts_at: start.to_rfc3339(),
            ends_at: end.to_rfc3339(),
            calendar_name: "Work".into(),
            attendees: Vec::new(),
            join_service: None,
            join_url: None,
            notes: None,
        }
    }

    #[test]
    fn picks_event_in_progress() {
        let now = Utc::now();
        let events = vec![event("in-progress", -10, 30, now)];
        let picked = pick_event(&events, now).expect("should match in-progress event");
        assert_eq!(picked.id, "in-progress");
    }

    #[test]
    fn picks_event_starting_within_lead() {
        let now = Utc::now();
        let events = vec![event("soon", 4, 30, now)];
        let picked = pick_event(&events, now).expect("should match event within 5m lead");
        assert_eq!(picked.id, "soon");
    }

    #[test]
    fn ignores_too_far_ahead_ended_and_all_day() {
        let now = Utc::now();
        let events = vec![
            event("too-far", 6, 30, now),
            event("ended", -45, 30, now),
            event("exact-end", -30, 30, now),
            event("all-day-8h", -60, 8 * 60, now),
            event("all-day-24h", -120, 24 * 60, now),
        ];
        assert_eq!(pick_event(&events, now), None);
    }

    #[test]
    fn prefers_latest_start_among_qualifying_events() {
        let now = Utc::now();
        let events = vec![
            event("earlier", -20, 60, now),
            event("later-in-progress", -5, 30, now),
            event("starting-soon", 3, 30, now),
            event("all-day", -10, 10 * 60, now),
        ];
        let picked = pick_event(&events, now).expect("should pick latest qualifying start");
        assert_eq!(picked.id, "starting-soon");
    }
}
