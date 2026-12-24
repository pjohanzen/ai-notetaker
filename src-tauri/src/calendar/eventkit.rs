//! Thin EventKit boundary plus pure mapping/filtering helpers.
//!
//! EventKit objects never escape the locked closure that read them; everything returned
//! is copied into plain Rust types.

use std::sync::{Mutex, OnceLock};

use block2::RcBlock;
use chrono::{DateTime, SecondsFormat, Utc};
use objc2::{
    AnyThread, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool},
};
use objc2_event_kit::{
    EKAuthorizationStatus, EKEntityType, EKEvent, EKEventStatus, EKEventStore, EKParticipant,
    EKParticipantStatus, EKParticipantType,
};
use objc2_foundation::{NSDate, NSError, NSString, NSURL};
use tokio::sync::oneshot;

use crate::contracts::{AppError, AppResult, Attendee, BoxFuture, CalendarEvent, PermissionState};

/// Holds the single process-wide `EKEventStore` so it stays registered for change
/// notifications and avoids repeated store setup.
struct SharedEventStore(Retained<EKEventStore>);

// SAFETY: Every access to the contained `EKEventStore` is serialized by `Mutex`, and
// EventKit objects fetched from it are copied into plain Rust structs before unlocking.
unsafe impl Send for SharedEventStore {}

fn shared_store() -> &'static Mutex<SharedEventStore> {
    static STORE: OnceLock<Mutex<SharedEventStore>> = OnceLock::new();
    STORE.get_or_init(|| {
        // SAFETY: Standard EventKit initializer; does not prompt for permission.
        let store = unsafe { EKEventStore::init(EKEventStore::alloc()) };
        Mutex::new(SharedEventStore(store))
    })
}

pub(crate) fn with_event_store<R>(f: impl FnOnce(&EKEventStore) -> R) -> R {
    let guard = shared_store()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    f(&guard.0)
}

/// Raw pointer to the singleton `EKEventStore` as `AnyObject` for notification filtering.
///
/// The pointer stays valid for the lifetime of the process because the store lives in a
/// static `OnceLock` and is never replaced or dropped.
pub(crate) fn event_store_object_ptr() -> *const AnyObject {
    with_event_store(|store| {
        let ptr: *const EKEventStore = store;
        ptr.cast::<AnyObject>()
    })
}

pub(crate) fn permission() -> PermissionState {
    // SAFETY: Class method; does not touch any store instance or show a prompt.
    let status = unsafe { EKEventStore::authorizationStatusForEntityType(EKEntityType::Event) };
    map_authorization_status(status.0)
}

pub(crate) fn request_permission() -> BoxFuture<'static, AppResult<PermissionState>> {
    Box::pin(async move {
        let rx = {
            let (tx, rx) = oneshot::channel::<()>();
            let tx_cell = Mutex::new(Some(tx));
            let block = RcBlock::new(move |_granted: Bool, _error: *mut NSError| {
                if let Ok(mut guard) = tx_cell.lock()
                    && let Some(sender) = guard.take()
                {
                    let _ = sender.send(());
                }
            });
            with_event_store(|store| {
                // SAFETY: `RcBlock::as_ptr` matches `EKEventStoreRequestAccessCompletionHandler`;
                // EventKit copies the block before returning and invokes it when the user responds.
                unsafe {
                    store.requestFullAccessToEventsWithCompletion(RcBlock::as_ptr(&block));
                }
            });
            rx
        };
        rx.await.map_err(|_| {
            AppError::Storage("Calendar permission prompt did not complete.".into())
        })?;
        Ok(permission())
    })
}

pub(crate) fn events_between(
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> AppResult<Vec<CalendarEvent>> {
    if permission() != PermissionState::Granted {
        return Err(AppError::CalendarDenied(
            "Allow calendar access to see upcoming meetings.".into(),
        ));
    }
    if to <= from {
        return Ok(Vec::new());
    }

    let raw_events = with_event_store(|store| {
        let start_date = NSDate::dateWithTimeIntervalSince1970(datetime_to_epoch_secs(from));
        let end_date = NSDate::dateWithTimeIntervalSince1970(datetime_to_epoch_secs(to));
        // SAFETY: Both `NSDate` values are valid and `calendars: None` searches all calendars.
        let predicate = unsafe {
            store.predicateForEventsWithStartDate_endDate_calendars(&start_date, &end_date, None)
        };
        // SAFETY: `predicate` was just created by this exact `EKEventStore`.
        let matches = unsafe { store.eventsMatchingPredicate(&predicate) };

        let mut copied = Vec::with_capacity(matches.count());
        for event in matches.iter() {
            copied.push(copy_ek_event(&event));
        }
        copied
    });

    let mut events: Vec<CalendarEvent> = raw_events.into_iter().filter_map(map_event).collect();
    events.sort_by(|a, b| {
        a.starts_at
            .cmp(&b.starts_at)
            .then_with(|| a.ends_at.cmp(&b.ends_at))
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(events)
}

fn datetime_to_epoch_secs(dt: DateTime<Utc>) -> f64 {
    dt.timestamp() as f64 + f64::from(dt.timestamp_subsec_nanos()) / 1_000_000_000.0
}

fn copy_ek_event(event: &EKEvent) -> RawEvent {
    // SAFETY: All getters below are read inside the locked store closure on a live `EKEvent`.
    // EventKit does not promise a title or dates, and the generated getters panic on nil,
    // which ends the release app. `msg_send!` with an `Option` accepts nil.
    unsafe {
        let title: Option<Retained<NSString>> = msg_send![event, title];
        let notes: Option<Retained<NSString>> = msg_send![event, notes];
        let url: Option<Retained<NSURL>> = msg_send![event, URL];
        let url = url
            .and_then(|url| url.absoluteString())
            .map(|s| s.to_string());
        let location: Option<Retained<NSString>> = msg_send![event, location];
        let location = location.map(|s| s.to_string());
        let start: Option<Retained<NSDate>> = msg_send![event, startDate];
        let end: Option<Retained<NSDate>> = msg_send![event, endDate];
        let event_identifier = event.eventIdentifier().map(|s| s.to_string());
        let external_identifier = event
            .calendarItemExternalIdentifier()
            .map(|s| s.to_string());
        let is_recurring = event.hasRecurrenceRules() || event.isDetached();
        let title = title.map(|s| s.to_string()).unwrap_or_default();
        let notes = notes.map(|s| s.to_string());
        let starts_at = start.and_then(|date| nsdate_to_utc(date.timeIntervalSince1970()));
        let ends_at = end.and_then(|date| nsdate_to_utc(date.timeIntervalSince1970()));
        let calendar_name = event
            .calendar()
            .map(|c| c.title().to_string())
            .unwrap_or_default();
        let is_all_day = event.isAllDay();
        let is_cancelled = event.status() == EKEventStatus::Canceled;

        let attendees = event
            .attendees()
            .map(|arr| arr.iter().map(|p| copy_ek_participant(&p)).collect())
            .unwrap_or_default();
        let organizer = event.organizer().map(|p| copy_ek_participant(&p));

        RawEvent {
            event_identifier,
            external_identifier,
            is_recurring,
            title,
            starts_at,
            ends_at,
            calendar_name,
            is_all_day,
            is_cancelled,
            attendees,
            organizer,
            url,
            location,
            notes,
        }
    }
}

fn copy_ek_participant(participant: &EKParticipant) -> RawParticipant {
    // SAFETY: Read inside the locked store closure on a live `EKParticipant`.
    unsafe {
        let name = participant.name().map(|s| s.to_string());
        // Declared as always present, but nil for some invitations. See `copy_ek_event`.
        let url: Option<Retained<NSURL>> = msg_send![participant, URL];
        let url = url
            .and_then(|url| url.absoluteString())
            .map(|s| s.to_string());
        let is_current_user = participant.isCurrentUser();
        let is_declined = participant.participantStatus() == EKParticipantStatus::Declined;
        let is_room_or_resource = matches!(
            participant.participantType(),
            EKParticipantType::Room | EKParticipantType::Resource
        );
        RawParticipant {
            name,
            url,
            is_current_user,
            is_declined,
            is_room_or_resource,
        }
    }
}

// ------------------------------------------------------------------ pure edge

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawParticipant {
    pub name: Option<String>,
    pub url: Option<String>,
    pub is_current_user: bool,
    pub is_declined: bool,
    pub is_room_or_resource: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RawEvent {
    pub event_identifier: Option<String>,
    pub external_identifier: Option<String>,
    pub is_recurring: bool,
    pub title: String,
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    pub calendar_name: String,
    pub is_all_day: bool,
    pub is_cancelled: bool,
    pub attendees: Vec<RawParticipant>,
    pub organizer: Option<RawParticipant>,
    pub url: Option<String>,
    pub location: Option<String>,
    /// Free text. Only used to seed the co-pilot agenda and to find the join link.
    pub notes: Option<String>,
}

/// Maps `EKAuthorizationStatus` raw values without prompting.
///
/// Full access is `Granted`; denied, restricted, and write-only are `Denied`; a status this
/// version does not know is `Unknown`.
pub(crate) fn map_authorization_status(raw: isize) -> PermissionState {
    if raw == EKAuthorizationStatus::FullAccess.0 {
        PermissionState::Granted
    } else if raw == EKAuthorizationStatus::NotDetermined.0 {
        PermissionState::NotDetermined
    } else if raw == EKAuthorizationStatus::Denied.0
        || raw == EKAuthorizationStatus::Restricted.0
        || raw == EKAuthorizationStatus::WriteOnly.0
    {
        PermissionState::Denied
    } else {
        PermissionState::Unknown
    }
}

pub(crate) fn nsdate_to_utc(secs_f64: f64) -> Option<DateTime<Utc>> {
    if !secs_f64.is_finite() {
        return None;
    }
    let floored = secs_f64.floor();
    let secs = floored as i64;
    let nanos = ((secs_f64 - floored) * 1_000_000_000.0).round() as u32;
    if nanos >= 1_000_000_000 {
        DateTime::from_timestamp(secs.checked_add(1)?, nanos - 1_000_000_000)
    } else {
        DateTime::from_timestamp(secs, nanos)
    }
}

pub(crate) fn format_rfc3339_utc(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(SecondsFormat::Secs, true)
}

pub(crate) fn occurrence_id(event_identifier: &str, starts_at: &str) -> String {
    format!("{event_identifier}@{starts_at}")
}

/// Extracts a lowercased email address from a `mailto:` URL, percent-decoding `%XX`
/// sequences and dropping query parameters. Returns `None` for any other scheme.
pub(crate) fn parse_mailto(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.len() < 7 {
        return None;
    }
    let (scheme, rest) = trimmed.split_at(7);
    if !scheme.eq_ignore_ascii_case("mailto:") {
        return None;
    }
    let addr_part = rest.split('?').next().unwrap_or(rest);
    let decoded = percent_decode(addr_part)?;
    let normalized = decoded.trim().to_lowercase();
    if normalized.is_empty() {
        None
    } else {
        Some(normalized)
    }
}

fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn normalize_name(name: Option<&str>) -> Option<String> {
    name.map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn map_participant(participant: &RawParticipant) -> Option<Attendee> {
    if participant.is_current_user || participant.is_room_or_resource {
        return None;
    }
    let name = normalize_name(participant.name.as_deref());
    let email = participant.url.as_deref().and_then(parse_mailto);
    if name.is_none() && email.is_none() {
        return None;
    }
    Some(Attendee { name, email })
}

fn same_attendee(a: &Attendee, b: &Attendee) -> bool {
    match (&a.email, &b.email) {
        (Some(ea), Some(eb)) => ea == eb,
        (None, None) => match (&a.name, &b.name) {
            (Some(na), Some(nb)) => na.eq_ignore_ascii_case(nb),
            _ => false,
        },
        _ => false,
    }
}

pub(crate) fn map_event(raw: RawEvent) -> Option<CalendarEvent> {
    if raw.is_all_day || raw.is_cancelled {
        return None;
    }
    if raw
        .attendees
        .iter()
        .any(|p| p.is_current_user && p.is_declined)
    {
        return None;
    }

    let raw_id = raw.event_identifier.as_deref()?.trim();
    if raw_id.is_empty() {
        return None;
    }

    let starts_dt = raw.starts_at?;
    let ends_dt = raw.ends_at?;
    let starts_at = format_rfc3339_utc(starts_dt);
    let ends_at = format_rfc3339_utc(ends_dt);
    let id = occurrence_id(raw_id, &starts_at);

    let series_id = if raw.is_recurring {
        raw.external_identifier
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    } else {
        None
    };

    let mut attendees: Vec<Attendee> = Vec::new();
    for participant in &raw.attendees {
        if let Some(mapped) = map_participant(participant) {
            if let Some(existing) = attendees.iter_mut().find(|a| same_attendee(a, &mapped)) {
                if existing.name.is_none() && mapped.name.is_some() {
                    existing.name = mapped.name;
                }
            } else {
                attendees.push(mapped);
            }
        }
    }

    if let Some(ref organizer) = raw.organizer
        && let Some(mapped) = map_participant(organizer)
    {
        if let Some(existing) = attendees.iter_mut().find(|a| same_attendee(a, &mapped)) {
            if existing.name.is_none() && mapped.name.is_some() {
                existing.name = mapped.name;
            }
        } else {
            attendees.push(mapped);
        }
    }

    let join = super::join::find(
        raw.url.as_deref(),
        raw.location.as_deref(),
        raw.notes.as_deref(),
    );

    Some(CalendarEvent {
        id,
        series_id,
        title: raw.title.trim().to_string(),
        starts_at,
        ends_at,
        calendar_name: raw.calendar_name.trim().to_string(),
        attendees,
        join_service: join.as_ref().map(|(service, _)| *service),
        join_url: join.map(|(_, url)| url),
        notes: raw
            .notes
            .map(|notes| notes.trim().to_string())
            .filter(|notes| !notes.is_empty()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    fn base_event() -> RawEvent {
        RawEvent {
            event_identifier: Some("EVT-1".into()),
            external_identifier: Some("EXT-1".into()),
            is_recurring: false,
            title: "Product Sync".into(),
            starts_at: Some(dt("2026-06-01T09:00:00Z")),
            ends_at: Some(dt("2026-06-01T09:30:00Z")),
            calendar_name: "Work".into(),
            is_all_day: false,
            is_cancelled: false,
            attendees: Vec::new(),
            organizer: None,
            url: None,
            location: None,
            notes: None,
        }
    }

    #[test]
    fn event_notes_are_trimmed_and_blank_notes_dropped() {
        let mut ev = base_event();
        ev.notes = Some("\n  - Budget\n  - Hiring  \n".into());
        assert_eq!(
            map_event(ev).unwrap().notes.as_deref(),
            Some("- Budget\n  - Hiring")
        );
        let mut blank = base_event();
        blank.notes = Some(" \n ".into());
        assert_eq!(map_event(blank).unwrap().notes, None);
    }

    #[test]
    fn authorization_status_mapping() {
        assert_eq!(
            map_authorization_status(EKAuthorizationStatus::FullAccess.0),
            PermissionState::Granted
        );
        assert_eq!(
            map_authorization_status(EKAuthorizationStatus::NotDetermined.0),
            PermissionState::NotDetermined
        );
        assert_eq!(
            map_authorization_status(EKAuthorizationStatus::Denied.0),
            PermissionState::Denied
        );
        assert_eq!(
            map_authorization_status(EKAuthorizationStatus::Restricted.0),
            PermissionState::Denied
        );
        assert_eq!(
            map_authorization_status(EKAuthorizationStatus::WriteOnly.0),
            PermissionState::Denied
        );
        assert_eq!(map_authorization_status(99), PermissionState::Unknown);
    }

    #[test]
    fn filters_all_day_cancelled_declined_and_missing_id() {
        let mut all_day = base_event();
        all_day.is_all_day = true;
        assert!(map_event(all_day).is_none());

        let mut cancelled = base_event();
        cancelled.is_cancelled = true;
        assert!(map_event(cancelled).is_none());

        let mut declined = base_event();
        declined.attendees.push(RawParticipant {
            name: Some("Me".into()),
            url: Some("mailto:me@example.com".into()),
            is_current_user: true,
            is_declined: true,
            is_room_or_resource: false,
        });
        assert!(map_event(declined).is_none());

        let mut missing_id = base_event();
        missing_id.event_identifier = None;
        assert!(map_event(missing_id).is_none());

        let mut blank_id = base_event();
        blank_id.event_identifier = Some("   ".into());
        assert!(map_event(blank_id).is_none());

        // Another attendee declining must not drop the event.
        let mut other_declined = base_event();
        other_declined.attendees.push(RawParticipant {
            name: Some("Alice".into()),
            url: Some("mailto:alice@example.com".into()),
            is_current_user: false,
            is_declined: true,
            is_room_or_resource: false,
        });
        assert!(map_event(other_declined).is_some());
    }

    #[test]
    fn mailto_parsing_handles_encoding_case_queries_and_other_schemes() {
        assert_eq!(
            parse_mailto("mailto:Alice%2BWork%40Example.COM"),
            Some("alice+work@example.com".into())
        );
        assert_eq!(
            parse_mailto("MAILTO:bob%2Esmith@acme.org?subject=Hello"),
            Some("bob.smith@acme.org".into())
        );
        assert_eq!(
            parse_mailto("mailto:carol+tag@example.com"),
            Some("carol+tag@example.com".into())
        );
        assert_eq!(parse_mailto("https://example.com/alice"), None);
        assert_eq!(parse_mailto("tel:+15551234567"), None);
        assert_eq!(parse_mailto("mailto:?subject=Empty"), None);
        assert_eq!(parse_mailto("mailto:"), None);
        assert_eq!(parse_mailto("invalid"), None);
    }

    #[test]
    fn occurrence_ids_and_series_id_for_repeating_events() {
        let one_off = map_event(base_event()).unwrap();
        assert_eq!(one_off.id, "EVT-1@2026-06-01T09:00:00Z");
        assert_eq!(one_off.series_id, None);

        let mut first = base_event();
        first.is_recurring = true;
        let mut second = base_event();
        second.is_recurring = true;
        second.starts_at = Some(dt("2026-06-08T09:00:00Z"));
        second.ends_at = Some(dt("2026-06-08T09:30:00Z"));

        let mapped_first = map_event(first).unwrap();
        let mapped_second = map_event(second).unwrap();
        assert_ne!(mapped_first.id, mapped_second.id);
        assert_eq!(mapped_first.series_id.as_deref(), Some("EXT-1"));
        assert_eq!(mapped_second.series_id.as_deref(), Some("EXT-1"));
    }

    #[test]
    fn attendee_filtering_rooms_current_user_organizer_and_no_email() {
        let mut ev = base_event();
        ev.attendees = vec![
            RawParticipant {
                name: Some("Me".into()),
                url: Some("mailto:me@example.com".into()),
                is_current_user: true,
                is_declined: false,
                is_room_or_resource: false,
            },
            RawParticipant {
                name: Some("Conf Room B".into()),
                url: Some("mailto:room-b@example.com".into()),
                is_current_user: false,
                is_declined: false,
                is_room_or_resource: true,
            },
            RawParticipant {
                name: Some("Alice Chen".into()),
                url: Some("https://directory.example.com/alice".into()),
                is_current_user: false,
                is_declined: false,
                is_room_or_resource: false,
            },
            RawParticipant {
                name: None,
                url: Some("mailto:bob@example.com".into()),
                is_current_user: false,
                is_declined: false,
                is_room_or_resource: false,
            },
        ];
        ev.organizer = Some(RawParticipant {
            name: Some("Bob Jones".into()),
            url: Some("mailto:BOB@example.com".into()),
            is_current_user: false,
            is_declined: false,
            is_room_or_resource: false,
        });

        let mapped = map_event(ev).unwrap();
        assert_eq!(
            mapped.attendees,
            vec![
                Attendee {
                    name: Some("Alice Chen".into()),
                    email: None,
                },
                Attendee {
                    name: Some("Bob Jones".into()),
                    email: Some("bob@example.com".into()),
                },
            ]
        );

        // Organizer not in attendee list is appended unless it is the current user.
        let mut ev2 = base_event();
        ev2.organizer = Some(RawParticipant {
            name: Some("Dana Lee".into()),
            url: Some("mailto:dana@example.com".into()),
            is_current_user: false,
            is_declined: false,
            is_room_or_resource: false,
        });
        assert_eq!(map_event(ev2).unwrap().attendees.len(), 1);

        let mut ev3 = base_event();
        ev3.organizer = Some(RawParticipant {
            name: Some("Me".into()),
            url: Some("mailto:me@example.com".into()),
            is_current_user: true,
            is_declined: false,
            is_room_or_resource: false,
        });
        assert!(map_event(ev3).unwrap().attendees.is_empty());
    }
}
