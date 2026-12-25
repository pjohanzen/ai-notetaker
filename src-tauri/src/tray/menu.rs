//! The menu bar item's menu and title as plain values, so they are tested without macOS.

use chrono::{DateTime, TimeDelta, Utc};

use crate::contracts::{
    CalendarEvent, JoinService, MeetingDetection, PrivacyMode, TRAY_START_LEAD_MS,
};

/// What the menu shows, read from the app's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MenuState {
    pub recording: bool,
    pub detection: Option<MeetingDetection>,
    /// The next event that has not ended. `None` without calendar access.
    pub next_event: Option<CalendarEvent>,
    /// `None` when Settings could not be read: the line is left out rather than guessed.
    pub privacy: Option<PrivacyMode>,
    pub window_visible: bool,
}

/// What a click on an item does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuAction {
    /// Start from the detection prompt, against its matched event when there is one.
    StartDetected {
        event_id: Option<String>,
    },
    Snooze {
        detection_id: String,
    },
    Dismiss {
        detection_id: String,
    },
    Start,
    StartVoiceMemo,
    Stop,
    StartEvent {
        event_id: String,
    },
    /// Record against the event, then open its call.
    JoinEvent {
        event_id: String,
    },
    ShowWindow,
    HideWindow,
    Quit,
}

const PREFIX: &str = "tray:";

impl MenuAction {
    pub fn to_id(&self) -> String {
        match self {
            Self::StartDetected { event_id: None } => format!("{PREFIX}detect-start"),
            Self::StartDetected {
                event_id: Some(event_id),
            } => format!("{PREFIX}detect-start:{event_id}"),
            Self::Snooze { detection_id } => format!("{PREFIX}snooze:{detection_id}"),
            Self::Dismiss { detection_id } => format!("{PREFIX}dismiss:{detection_id}"),
            Self::Start => format!("{PREFIX}start"),
            Self::StartVoiceMemo => format!("{PREFIX}voice-memo"),
            Self::Stop => format!("{PREFIX}stop"),
            Self::StartEvent { event_id } => format!("{PREFIX}event:{event_id}"),
            Self::JoinEvent { event_id } => format!("{PREFIX}join:{event_id}"),
            Self::ShowWindow => format!("{PREFIX}show"),
            Self::HideWindow => format!("{PREFIX}hide"),
            Self::Quit => format!("{PREFIX}quit"),
        }
    }

    /// `None` for ids that are not ours, or a disabled line's.
    pub fn from_id(id: &str) -> Option<Self> {
        let rest = id.strip_prefix(PREFIX)?;
        let (kind, arg) = match rest.split_once(':') {
            Some((kind, arg)) => (kind, Some(arg.to_owned())),
            None => (rest, None),
        };
        Some(match (kind, arg) {
            ("detect-start", event_id) => Self::StartDetected { event_id },
            ("snooze", Some(detection_id)) => Self::Snooze { detection_id },
            ("dismiss", Some(detection_id)) => Self::Dismiss { detection_id },
            ("start", None) => Self::Start,
            ("voice-memo", None) => Self::StartVoiceMemo,
            ("stop", None) => Self::Stop,
            ("event", Some(event_id)) => Self::StartEvent { event_id },
            ("join", Some(event_id)) => Self::JoinEvent { event_id },
            ("show", None) => Self::ShowWindow,
            ("hide", None) => Self::HideWindow,
            ("quit", None) => Self::Quit,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    Item {
        /// Every item needs a unique id; disabled lines get one that maps to no action.
        id: String,
        label: String,
        enabled: bool,
    },
    Separator,
}

fn action(action: MenuAction, label: impl Into<String>, enabled: bool) -> Entry {
    Entry::Item {
        id: action.to_id(),
        label: label.into(),
        enabled,
    }
}

fn line(name: &str, label: impl Into<String>) -> Entry {
    Entry::Item {
        id: format!("{PREFIX}info-{name}"),
        label: label.into(),
        enabled: false,
    }
}

fn service_name(service: JoinService) -> &'static str {
    match service {
        JoinService::Zoom => "Zoom",
        JoinService::GoogleMeet => "Google Meet",
        JoinService::Teams => "Teams",
        JoinService::Webex => "Webex",
    }
}

/// The menu, top to bottom. `clock` writes a time of day the way this Mac does.
pub fn menu_model(
    state: &MenuState,
    now: DateTime<Utc>,
    clock: &dyn Fn(DateTime<Utc>) -> String,
) -> Vec<Entry> {
    let mut entries = Vec::new();

    if let Some(detection) = &state.detection {
        let subject = detection
            .event
            .as_ref()
            .map(|event| event.title.clone())
            .or_else(|| detection.app_name.clone())
            .unwrap_or_else(|| "microphone in use".into());
        entries.push(line("detected", format!("Meeting detected: {subject}")));
        entries.push(action(
            MenuAction::StartDetected {
                event_id: detection.event.as_ref().map(|event| event.id.clone()),
            },
            "Start Recording",
            !state.recording,
        ));
        entries.push(action(
            MenuAction::Snooze {
                detection_id: detection.id.clone(),
            },
            "Snooze 30 Minutes",
            true,
        ));
        entries.push(action(
            MenuAction::Dismiss {
                detection_id: detection.id.clone(),
            },
            "Dismiss",
            true,
        ));
        entries.push(Entry::Separator);
    }

    if state.recording {
        entries.push(action(MenuAction::Stop, "Stop Recording", true));
    } else {
        entries.push(action(MenuAction::Start, "Start Recording", true));
        entries.push(action(MenuAction::StartVoiceMemo, "Quick Voice Memo", true));
    }

    if let Some(event) = &state.next_event
        && let Some(start) = parse_time(&event.starts_at)
    {
        let soon = start <= now + TimeDelta::milliseconds(TRAY_START_LEAD_MS);
        let clickable = soon && !state.recording;
        entries.push(action(
            MenuAction::StartEvent {
                event_id: event.id.clone(),
            },
            format!("{} at {}", event.title, clock(start)),
            clickable,
        ));
        if clickable && let Some(service) = event.join_service {
            entries.push(action(
                MenuAction::JoinEvent {
                    event_id: event.id.clone(),
                },
                format!("Join & Record on {}", service_name(service)),
                true,
            ));
        }
    }

    if let Some(privacy) = state.privacy {
        entries.push(line(
            "privacy",
            match privacy {
                PrivacyMode::CloudFast => "Privacy: Cloud (Fast)",
                PrivacyMode::LocalOnly => "Privacy: Local-Only",
            },
        ));
    }

    entries.push(Entry::Separator);
    entries.push(if state.window_visible {
        action(MenuAction::HideWindow, "Hide Window", true)
    } else {
        action(MenuAction::ShowWindow, "Show Window", true)
    });
    entries.push(Entry::Separator);
    entries.push(action(MenuAction::Quit, "Quit AI Notetaker", true));
    entries
}

/// The next event that has not ended: the earliest start among them.
pub fn next_event(events: &[CalendarEvent], now: DateTime<Utc>) -> Option<CalendarEvent> {
    events
        .iter()
        .filter_map(|event| {
            let start = parse_time(&event.starts_at)?;
            let end = parse_time(&event.ends_at)?;
            (end > now).then_some((start, event))
        })
        .min_by(|(a_start, a), (b_start, b)| a_start.cmp(b_start).then_with(|| a.id.cmp(&b.id)))
        .map(|(_, event)| event.clone())
}

/// When [`next_event`]'s line in the menu next changes by itself.
pub fn next_change(events: &[CalendarEvent], now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let event = next_event(events, now)?;
    let in_reach = parse_time(&event.starts_at)? - TimeDelta::milliseconds(TRAY_START_LEAD_MS);
    if in_reach > now {
        Some(in_reach)
    } else {
        parse_time(&event.ends_at)
    }
}

/// `12:34`, or `1:02:03` past an hour.
pub fn format_elapsed(elapsed_ms: i64) -> String {
    let total = elapsed_ms.max(0) / 1_000;
    let (hours, minutes, seconds) = (total / 3_600, (total / 60) % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|time| time.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-03-02T10:00:00Z")
            .map(|time| time.with_timezone(&Utc))
            .unwrap_or_default()
    }

    fn event(id: &str, start_offset_min: i64, duration_min: i64) -> CalendarEvent {
        let start = now() + TimeDelta::minutes(start_offset_min);
        CalendarEvent {
            id: id.into(),
            series_id: None,
            title: format!("Standup {id}"),
            starts_at: start.to_rfc3339(),
            ends_at: (start + TimeDelta::minutes(duration_min)).to_rfc3339(),
            calendar_name: "Work".into(),
            attendees: Vec::new(),
            join_service: None,
            join_url: None,
            notes: None,
        }
    }

    fn idle_state() -> MenuState {
        MenuState {
            recording: false,
            detection: None,
            next_event: None,
            privacy: Some(PrivacyMode::CloudFast),
            window_visible: true,
        }
    }

    fn items(entries: &[Entry]) -> Vec<(String, bool)> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Item { label, enabled, .. } => (label.clone(), *enabled),
                Entry::Separator => ("---".into(), false),
            })
            .collect()
    }

    fn find<'a>(entries: &'a [Entry], wanted: &str) -> Option<(&'a str, bool)> {
        entries.iter().find_map(|entry| match entry {
            Entry::Item { id, label, enabled } if label.starts_with(wanted) => {
                Some((id.as_str(), *enabled))
            }
            _ => None,
        })
    }

    /// Not the Mac's clock, so no test depends on its settings.
    fn utc_clock(time: DateTime<Utc>) -> String {
        time.format("%Hh%M").to_string()
    }

    #[test]
    fn idle_menu_is_start_voice_memo_privacy_window_and_quit() {
        let entries = menu_model(&idle_state(), now(), &utc_clock);
        assert_eq!(
            items(&entries),
            vec![
                ("Start Recording".into(), true),
                ("Quick Voice Memo".into(), true),
                ("Privacy: Cloud (Fast)".into(), false),
                ("---".into(), false),
                ("Hide Window".into(), true),
                ("---".into(), false),
                ("Quit AI Notetaker".into(), true),
            ]
        );
        assert_eq!(
            find(&entries, "Start Recording").map(|(id, _)| MenuAction::from_id(id)),
            Some(Some(MenuAction::Start))
        );
        assert_eq!(
            find(&entries, "Quick Voice Memo").map(|(id, _)| MenuAction::from_id(id)),
            Some(Some(MenuAction::StartVoiceMemo))
        );
    }

    #[test]
    fn recording_shows_stop_local_only_and_show_window() {
        let state = MenuState {
            recording: true,
            privacy: Some(PrivacyMode::LocalOnly),
            window_visible: false,
            ..idle_state()
        };
        let entries = menu_model(&state, now(), &utc_clock);
        assert_eq!(
            find(&entries, "Stop Recording").map(|(id, _)| MenuAction::from_id(id)),
            Some(Some(MenuAction::Stop))
        );
        assert!(find(&entries, "Start Recording").is_none());
        assert!(find(&entries, "Quick Voice Memo").is_none());
        assert_eq!(
            find(&entries, "Privacy: Local-Only").map(|(_, e)| e),
            Some(false)
        );
        assert_eq!(
            find(&entries, "Show Window").map(|(id, _)| MenuAction::from_id(id)),
            Some(Some(MenuAction::ShowWindow))
        );
    }

    #[test]
    fn the_calendar_line_changes_when_the_event_comes_in_reach_and_when_it_ends() {
        let lead = TimeDelta::milliseconds(TRAY_START_LEAD_MS);
        let later = event("later", 120, 30);
        let start = now() + TimeDelta::minutes(120);
        let events = [later.clone()];

        assert_eq!(next_change(&events, now()), Some(start - lead));
        assert_eq!(
            next_change(&events, start - lead),
            Some(start + TimeDelta::minutes(30))
        );
        assert_eq!(next_change(&events, start + TimeDelta::minutes(30)), None);
        assert_eq!(next_change(&[], now()), None);

        // Exactly then, one click starts it.
        let state = MenuState {
            next_event: Some(later),
            ..idle_state()
        };
        let clickable =
            |at| find(&menu_model(&state, at, &utc_clock), "Standup later").map(|(_, on)| on);
        assert_eq!(clickable(start - lead - TimeDelta::seconds(1)), Some(false));
        assert_eq!(clickable(start - lead), Some(true));
    }

    #[test]
    fn unreadable_privacy_mode_leaves_the_line_out() {
        let state = MenuState {
            privacy: None,
            ..idle_state()
        };
        assert!(find(&menu_model(&state, now(), &utc_clock), "Privacy").is_none());
    }

    #[test]
    fn next_event_within_lead_is_enabled_and_starts_against_it() {
        let state = MenuState {
            next_event: Some(event("e1", 29, 30)),
            ..idle_state()
        };
        let entries = menu_model(&state, now(), &utc_clock);
        let label = "Standup e1 at 10h29".to_owned();
        let (id, enabled) = find(&entries, &label).unwrap_or(("", false));
        assert!(enabled);
        assert_eq!(
            MenuAction::from_id(id),
            Some(MenuAction::StartEvent {
                event_id: "e1".into()
            })
        );
        // Right after Start Recording and Quick Voice Memo, before the privacy line.
        assert_eq!(items(&entries)[2].0, label);
    }

    #[test]
    fn next_event_further_ahead_than_lead_is_disabled() {
        let state = MenuState {
            next_event: Some(event("e1", 31, 30)),
            ..idle_state()
        };
        assert_eq!(
            find(&menu_model(&state, now(), &utc_clock), "Standup e1").map(|(_, e)| e),
            Some(false)
        );
    }

    #[test]
    fn next_event_at_exactly_the_lead_is_enabled() {
        let state = MenuState {
            next_event: Some(event("e1", 30, 30)),
            ..idle_state()
        };
        assert_eq!(
            find(&menu_model(&state, now(), &utc_clock), "Standup e1").map(|(_, e)| e),
            Some(true)
        );
    }

    #[test]
    fn next_event_in_progress_is_enabled_but_not_while_recording() {
        let mut state = MenuState {
            next_event: Some(event("e1", -10, 30)),
            ..idle_state()
        };
        assert_eq!(
            find(&menu_model(&state, now(), &utc_clock), "Standup e1").map(|(_, e)| e),
            Some(true)
        );
        state.recording = true;
        assert_eq!(
            find(&menu_model(&state, now(), &utc_clock), "Standup e1").map(|(_, e)| e),
            Some(false)
        );
    }

    fn call(id: &str, start_offset_min: i64, service: JoinService) -> CalendarEvent {
        CalendarEvent {
            join_service: Some(service),
            ..event(id, start_offset_min, 30)
        }
    }

    #[test]
    fn a_clickable_event_with_a_call_also_offers_join_and_record() {
        for (service, name) in [
            (JoinService::Zoom, "Zoom"),
            (JoinService::GoogleMeet, "Google Meet"),
            (JoinService::Teams, "Teams"),
            (JoinService::Webex, "Webex"),
        ] {
            let state = MenuState {
                next_event: Some(call("e:1", 5, service)),
                ..idle_state()
            };
            let entries = menu_model(&state, now(), &utc_clock);
            let shown = items(&entries);
            // Directly under the event's line.
            assert_eq!(shown[2].0, "Standup e:1 at 10h05");
            assert_eq!(shown[3], (format!("Join & Record on {name}"), true));
            assert_eq!(
                find(&entries, "Join & Record").map(|(id, _)| MenuAction::from_id(id)),
                Some(Some(MenuAction::JoinEvent {
                    event_id: "e:1".into()
                }))
            );
        }
    }

    #[test]
    fn join_and_record_needs_a_call_an_event_in_reach_and_no_recording() {
        let offered = |next_event, recording| {
            let state = MenuState {
                next_event: Some(next_event),
                recording,
                ..idle_state()
            };
            find(&menu_model(&state, now(), &utc_clock), "Join & Record").is_some()
        };
        assert!(offered(call("e1", 30, JoinService::Zoom), false));
        assert!(!offered(call("e1", 31, JoinService::Zoom), false));
        assert!(!offered(call("e1", -5, JoinService::Zoom), true));
        assert!(!offered(event("e1", 5, 30), false));
    }

    #[test]
    fn no_event_leaves_the_line_out() {
        let entries = menu_model(&idle_state(), now(), &utc_clock);
        assert!(
            entries
                .iter()
                .all(|entry| !matches!(entry, Entry::Item { id, .. } if id.contains("event:")))
        );
    }

    #[test]
    fn next_event_is_the_earliest_that_has_not_ended() {
        let events = vec![
            event("ended", -60, 30),
            event("later", 90, 30),
            event("in-progress", -10, 30),
            event("soon", 20, 30),
        ];
        assert_eq!(
            next_event(&events, now()).map(|event| event.id),
            Some("in-progress".into())
        );
        assert_eq!(next_event(&[event("ended", -60, 60)], now()), None);
        assert_eq!(next_event(&[], now()), None);
    }

    fn detection(event: Option<CalendarEvent>, app_name: Option<&str>) -> MeetingDetection {
        MeetingDetection {
            id: "d1".into(),
            started_at: "2026-03-02T09:59:00Z".into(),
            app_name: app_name.map(str::to_owned),
            event,
        }
    }

    #[test]
    fn detection_lines_come_first_and_name_the_event() {
        let state = MenuState {
            detection: Some(detection(Some(event("e1", -1, 30)), Some("Zoom"))),
            ..idle_state()
        };
        let entries = menu_model(&state, now(), &utc_clock);
        let shown = items(&entries);
        assert_eq!(shown[0], ("Meeting detected: Standup e1".into(), false));
        assert_eq!(shown[1], ("Start Recording".into(), true));
        assert_eq!(shown[2], ("Snooze 30 Minutes".into(), true));
        assert_eq!(shown[3], ("Dismiss".into(), true));
        assert_eq!(shown[4].0, "---");
        assert_eq!(shown[5], ("Start Recording".into(), true));

        let ids: Vec<Option<MenuAction>> = entries
            .iter()
            .take(4)
            .map(|entry| match entry {
                Entry::Item { id, .. } => MenuAction::from_id(id),
                Entry::Separator => None,
            })
            .collect();
        assert_eq!(
            ids,
            vec![
                None,
                Some(MenuAction::StartDetected {
                    event_id: Some("e1".into())
                }),
                Some(MenuAction::Snooze {
                    detection_id: "d1".into()
                }),
                Some(MenuAction::Dismiss {
                    detection_id: "d1".into()
                }),
            ]
        );
    }

    #[test]
    fn detection_without_event_names_the_app_or_the_microphone() {
        let with_app = MenuState {
            detection: Some(detection(None, Some("Zoom"))),
            ..idle_state()
        };
        assert_eq!(
            items(&menu_model(&with_app, now(), &utc_clock))[0].0,
            "Meeting detected: Zoom"
        );
        let unnamed = MenuState {
            detection: Some(detection(None, None)),
            ..idle_state()
        };
        let entries = menu_model(&unnamed, now(), &utc_clock);
        assert_eq!(items(&entries)[0].0, "Meeting detected: microphone in use");
        assert_eq!(
            find(&entries, "Start Recording").map(|(id, _)| MenuAction::from_id(id)),
            Some(Some(MenuAction::StartDetected { event_id: None }))
        );
    }

    #[test]
    fn every_item_id_is_unique() {
        let state = MenuState {
            detection: Some(detection(Some(event("e1", -1, 30)), None)),
            next_event: Some(call("e1", -1, JoinService::Zoom)),
            ..idle_state()
        };
        let ids: Vec<String> = menu_model(&state, now(), &utc_clock)
            .into_iter()
            .filter_map(|entry| match entry {
                Entry::Item { id, .. } => Some(id),
                Entry::Separator => None,
            })
            .collect();
        let unique: std::collections::HashSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn voice_memo_round_trips_and_is_only_offered_while_idle() {
        assert_eq!(MenuAction::StartVoiceMemo.to_id(), "tray:voice-memo");
        assert_eq!(
            MenuAction::from_id("tray:voice-memo"),
            Some(MenuAction::StartVoiceMemo)
        );

        let idle = menu_model(&idle_state(), now(), &utc_clock);
        let shown = items(&idle);
        assert_eq!(shown[0], ("Start Recording".into(), true));
        assert_eq!(shown[1], ("Quick Voice Memo".into(), true));
        assert_eq!(
            find(&idle, "Quick Voice Memo").map(|(id, _)| MenuAction::from_id(id)),
            Some(Some(MenuAction::StartVoiceMemo))
        );

        let recording = MenuState {
            recording: true,
            ..idle_state()
        };
        let entries = menu_model(&recording, now(), &utc_clock);
        assert!(find(&entries, "Quick Voice Memo").is_none());
        assert!(find(&entries, "Stop Recording").is_some());
    }

    #[test]
    fn action_ids_round_trip_and_foreign_ids_are_ignored() {
        let actions = [
            MenuAction::StartDetected { event_id: None },
            MenuAction::StartDetected {
                event_id: Some("x:y".into()),
            },
            MenuAction::Snooze {
                detection_id: "d".into(),
            },
            MenuAction::Dismiss {
                detection_id: "d".into(),
            },
            MenuAction::Start,
            MenuAction::StartVoiceMemo,
            MenuAction::Stop,
            MenuAction::StartEvent {
                event_id: "id:with:colons".into(),
            },
            MenuAction::JoinEvent {
                event_id: "id:with:colons".into(),
            },
            MenuAction::ShowWindow,
            MenuAction::HideWindow,
            MenuAction::Quit,
        ];
        for action in actions {
            assert_eq!(MenuAction::from_id(&action.to_id()), Some(action));
        }
        assert_eq!(MenuAction::from_id("tray:info-privacy"), None);
        assert_eq!(MenuAction::from_id("quit"), None);
        assert_eq!(MenuAction::from_id("tray:start:extra"), None);
    }

    #[test]
    fn elapsed_title_formats_minutes_then_hours() {
        assert_eq!(format_elapsed(0), "0:00");
        assert_eq!(format_elapsed(999), "0:00");
        assert_eq!(format_elapsed(5_000), "0:05");
        assert_eq!(format_elapsed(754_000), "12:34");
        assert_eq!(format_elapsed(3_599_999), "59:59");
        assert_eq!(format_elapsed(3_600_000), "1:00:00");
        assert_eq!(format_elapsed(3_723_000), "1:02:03");
        assert_eq!(format_elapsed(-5), "0:00");
    }
}
