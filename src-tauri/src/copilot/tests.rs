use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use tempfile::TempDir;

use crate::{
    contracts::{
        AGENDA_ITEM_MAX_CHARS, AGENDA_SEED_MAX_ITEMS, AgendaItem, AgendaOwner, AgendaSource,
        Attendee, COPILOT_MAX_CARDS, COPILOT_RECALL_INTERVAL_SECS, CalendarEvent, CommitmentFilter,
        MarkerKind, Meeting, MeetingStatus, PrivacyMode, SegmentDraft, Settings, Track,
        TranscriptSegment,
    },
    memory,
    storage::Store,
};

use super::{
    agenda_from_notes,
    engine::{AgendaMatcher, CopilotEngine, SETTINGS_REFRESH_INTERVAL, WINDOW_MAX_SEGMENTS},
    prepare_agenda,
};

struct TestEnv {
    _root: TempDir,
    store: Store,
}

impl TestEnv {
    fn new() -> Self {
        let root = TempDir::new().unwrap();
        let db_path = root.path().join("data").join("notetaker.sqlite3");
        let audio_dir = root.path().join("audio");
        let vault_dir = root.path().join("vault");
        fs::create_dir_all(&audio_dir).unwrap();
        fs::create_dir_all(&vault_dir).unwrap();

        let store = Store::open_with_trasher(
            &db_path,
            &audio_dir,
            Box::new(|path: &Path| {
                let _ = fs::remove_file(path);
                Ok(())
            }),
        )
        .unwrap();

        store
            .save_settings(&Settings {
                vault_path: Some(vault_dir.to_string_lossy().into_owned()),
                copilot_enabled: true,
                ..Settings::default()
            })
            .unwrap();

        Self { _root: root, store }
    }

    fn set_copilot_enabled(&self, enabled: bool) {
        let mut settings = self.store.settings().unwrap();
        settings.copilot_enabled = enabled;
        self.store.save_settings(&settings).unwrap();
    }

    fn create_indexed_meeting(
        &self,
        title: &str,
        notes: &str,
        segments: &[(&str, i64, i64)],
        attendees: &[(&str, &str)],
        local_only: bool,
    ) -> Meeting {
        let mut settings = self.store.settings().unwrap();
        let prev_mode = settings.privacy_mode;
        settings.privacy_mode = if local_only {
            PrivacyMode::LocalOnly
        } else {
            PrivacyMode::CloudFast
        };
        self.store.save_settings(&settings).unwrap();

        let meeting = self
            .store
            .create_meeting(Some(title), MeetingStatus::Ready)
            .unwrap();

        settings.privacy_mode = prev_mode;
        self.store.save_settings(&settings).unwrap();

        if !notes.is_empty() {
            self.store.save_raw_notes(&meeting.id, notes, &[]).unwrap();
        }
        if !segments.is_empty() {
            let drafts: Vec<SegmentDraft> = segments
                .iter()
                .map(|(text, start_ms, end_ms)| SegmentDraft {
                    track: Track::Others,
                    speaker_label: "Speaker 1".into(),
                    start_ms: *start_ms,
                    end_ms: *end_ms,
                    text: (*text).to_owned(),
                    is_final: true,
                })
                .collect();
            self.store.insert_segments(&meeting.id, &drafts).unwrap();
        }
        if !attendees.is_empty() {
            let event = CalendarEvent {
                id: format!("evt-{}", meeting.id),
                series_id: None,
                title: title.to_owned(),
                starts_at: "2026-12-20T10:00:00Z".into(),
                ends_at: "2026-12-20T10:30:00Z".into(),
                calendar_name: "Work".into(),
                attendees: attendees
                    .iter()
                    .map(|(name, email)| Attendee {
                        name: Some((*name).to_owned()),
                        email: Some((*email).to_owned()),
                    })
                    .collect(),
                join_service: None,
                join_url: None,
                notes: None,
            };
            self.store.link_event(&meeting.id, &event).unwrap();
        }

        memory::index_meeting(&self.store, &meeting.id).unwrap();
        meeting
    }
}

fn final_seg(meeting_id: &str, id: &str, start_ms: i64, text: &str) -> TranscriptSegment {
    TranscriptSegment {
        id: id.to_owned(),
        meeting_id: meeting_id.to_owned(),
        track: Track::Others,
        speaker_label: "Speaker 1".into(),
        start_ms,
        end_ms: start_ms + 3_000,
        text: text.to_owned(),
        is_final: true,
    }
}

fn agenda_item(id: &str, text: &str, checked: bool) -> AgendaItem {
    AgendaItem {
        id: id.to_owned(),
        owner: AgendaOwner::Meeting {
            meeting_id: "m1".into(),
        },
        position: 0,
        text: text.to_owned(),
        checked,
        checked_at_ms: None,
        source: AgendaSource::Calendar,
    }
}

// ---------------------------------------------------------------- agenda_from_notes

#[test]
fn agenda_from_notes_parses_bullets_numbers_and_checkboxes() {
    let notes = "\
Introductory header line that should be skipped because bullets exist
- Review Q3 budget
* Finalize launch timeline
• Confirm onboarding owners
· Check security audit
‣ Plan customer beta
1. Demo new billing flow
2) Sign off on SLA terms
[ ] Send contract draft
[x] Confirm legal review
- [ ] Prepare release notes
";
    let items = agenda_from_notes(notes);
    assert_eq!(
        items,
        vec![
            "Review Q3 budget",
            "Finalize launch timeline",
            "Confirm onboarding owners",
            "Check security audit",
            "Plan customer beta",
            "Demo new billing flow",
            "Sign off on SLA terms",
            "Send contract draft",
            "Confirm legal review",
            "Prepare release notes",
        ]
    );
}

#[test]
fn agenda_from_notes_falls_back_to_short_plain_lines() {
    let long_prose = "a ".repeat(70); // 140 chars > 120
    let notes = format!("Q4 hiring plan\n\n---\n{long_prose}\nCustomer retention review\n====\n");
    let items = agenda_from_notes(&notes);
    assert_eq!(items, vec!["Q4 hiring plan", "Customer retention review"]);
}

#[test]
fn agenda_from_notes_strips_html_and_decodes_entities() {
    let notes = "\
<div><p><b>Agenda</b></p><ul>\
<li>Review Q1 &amp; Q2 roadmap</li>\
<li>Confirm budget &lt; 50k</li>\
</ul><br/><div>Join Microsoft Teams Meeting</div>\
<p><a href=\"https://teams.microsoft.com/l/meetup\">Click here to join</a></p></div>";
    let items = agenda_from_notes(notes);
    assert_eq!(
        items,
        vec!["Agenda", "Review Q1 & Q2 roadmap", "Confirm budget < 50k"]
    );
}

#[test]
fn agenda_from_notes_skips_links_and_call_join_boilerplate() {
    let notes = "\
- Review Q4 migration milestones
- https://zoom.us/j/123456789
- http://example.com/agenda
- www.company.com/docs
- Join Zoom Meeting
- Meeting ID: 987 654 3210
- Passcode: 482910
- Password: secret
- Access PIN: 7742
- Dial-in: +1 (415) 555-0199
- Call 555-1234 for audio
- Join with Google Meet
- Microsoft Teams meeting
- Webex meeting number 12345
- Confirm 2026-12-24 launch date
";
    let items = agenda_from_notes(notes);
    assert_eq!(
        items,
        vec![
            "Review Q4 migration milestones",
            "Confirm 2026-12-24 launch date",
        ]
    );
}

#[test]
fn agenda_from_notes_truncates_long_items_deduplicates_and_caps() {
    let long_words = (0..60)
        .map(|i| format!("milestone{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut lines = vec![
        format!("- {long_words}"),
        "- Review Budget".into(),
        "- review budget".into(),
    ];
    for i in 1..=20 {
        lines.push(format!("- Topic number {i}"));
    }
    let items = agenda_from_notes(&lines.join("\n"));

    assert_eq!(items.len(), AGENDA_SEED_MAX_ITEMS);
    assert!(items[0].chars().count() <= AGENDA_ITEM_MAX_CHARS);
    assert!(!items[0].ends_with(char::is_whitespace));
    assert_eq!(items[1], "Review Budget");
    assert_eq!(items[2], "Topic number 1");
}

#[test]
fn agenda_from_notes_returns_empty_when_nothing_usable() {
    let notes = "\
---
https://meet.google.com/abc-defg-hij
Join Zoom Meeting
Meeting ID: 123 456 789
Passcode: 999999
Dial-in +1 800 555 0199
";
    assert!(agenda_from_notes(notes).is_empty());
    assert!(agenda_from_notes("   \n\n  ").is_empty());
}

// ---------------------------------------------------------------- agenda matcher

#[test]
fn matcher_suggests_on_overlap_and_ignores_stopwords_checked_and_repeats() {
    let items = vec![
        agenda_item("a1", "Review quarterly budgets and forecasts", false),
        agenda_item("a2", "Kubernetes", false), // single 5+ char term
        agenda_item("a3", "Plan", false),       // single <5 char term -> never alone
        agenda_item("a4", "Approve marketing spend", true), // checked -> ignored
    ];
    let mut matcher = AgendaMatcher::default();

    // Stop words alone never match.
    let stop_only = final_seg(
        "m1",
        "s0",
        1_000,
        "we are going to talk about this and that really soon",
    );
    assert!(matcher.match_segment("m1", &items, &stop_only).is_empty());

    // Single short term (<5 chars) does not match alone; checked item is ignored.
    let short_and_checked = final_seg(
        "m1",
        "s1",
        2_000,
        "let us plan and approve the marketing spend today",
    );
    assert!(
        matcher
            .match_segment("m1", &items, &short_and_checked)
            .is_empty()
    );

    // Light stemming ("reviewing", "budget", "forecasting") matches a1; single 5+ char term matches a2.
    let overlap = final_seg(
        "m1",
        "s2",
        5_000,
        "We are reviewing the budget and forecasting the Kubernetes rollout.",
    );
    let suggestions = matcher.match_segment("m1", &items, &overlap);
    assert_eq!(suggestions.len(), 2);
    assert_eq!(suggestions[0].item_id, "a1");
    assert_eq!(suggestions[0].timestamp_ms, 5_000);
    assert!(suggestions[0].matched_terms.len() >= 2);
    assert_eq!(suggestions[1].item_id, "a2");
    assert_eq!(suggestions[1].matched_terms, vec!["kubernete"]);

    // Repeating the same topic never suggests a1 or a2 a second time.
    let repeat = final_seg(
        "m1",
        "s3",
        9_000,
        "Still reviewing quarterly budgets and forecasts for Kubernetes.",
    );
    assert!(matcher.match_segment("m1", &items, &repeat).is_empty());

    // Interim segments are ignored.
    let mut interim = final_seg("m1", "s4", 10_000, "quarterly budgets");
    interim.is_final = false;
    assert!(matcher.match_segment("m1", &items, &interim).is_empty());
}

// ---------------------------------------------------------------- prior-context recall

#[test]
fn recall_returns_at_most_two_cards_from_distinct_meetings_excluding_current() {
    let env = TestEnv::new();

    let m1 = env.create_indexed_meeting(
        "Terraform Migration",
        "Terraform state locking prevented concurrent deployments.",
        &[
            (
                "Terraform state locking prevented concurrent deployments in staging.",
                12_000,
                16_000,
            ),
            (
                "Terraform state locking also ran cleanly in production.",
                40_000,
                44_000,
            ),
        ],
        &[],
        false,
    );
    let m2 = env.create_indexed_meeting(
        "Infra Postmortem",
        "",
        &[(
            "Terraform state locking failed once when DynamoDB throttled.",
            25_000,
            30_000,
        )],
        &[],
        true, // Local-Only meeting must still be included.
    );
    let _m3 = env.create_indexed_meeting(
        "Weekly Ops",
        "",
        &[(
            "Briefly mentioned terraform locking during standup.",
            5_000,
            8_000,
        )],
        &[],
        false,
    );
    // Current meeting also indexed with matching text: must NEVER appear in recall cards.
    let current = env.create_indexed_meeting(
        "Current Call",
        "Terraform state locking discussion happening right now.",
        &[(
            "Terraform state locking discussion happening right now.",
            1_000,
            4_000,
        )],
        &[],
        false,
    );

    let mut engine = CopilotEngine::new(&current.id);
    let t0 = Instant::now();
    let seg = final_seg(
        &current.id,
        "seg-1",
        5_000,
        "We should check how terraform state locking worked before.",
    );
    engine.observe_segment(&env.store, &seg, t0);

    let ctx = engine
        .tick_recall(&env.store, t0)
        .unwrap()
        .expect("expected recall cards");
    assert_eq!(ctx.meeting_id, current.id);
    assert_eq!(ctx.cards.len(), COPILOT_MAX_CARDS);
    assert_ne!(
        ctx.cards[0].citation.meeting_id,
        ctx.cards[1].citation.meeting_id
    );
    for card in &ctx.cards {
        assert_ne!(card.citation.meeting_id, current.id);
        assert!(!card.excerpt.is_empty());
        assert!(!card.matched_terms.is_empty());
    }
    let returned_ids: Vec<&str> = ctx
        .cards
        .iter()
        .map(|c| c.citation.meeting_id.as_str())
        .collect();
    assert!(returned_ids.contains(&m1.id.as_str()) || returned_ids.contains(&m2.id.as_str()));
}

#[test]
fn recall_attendee_boost_changes_order() {
    let env = TestEnv::new();

    // Meeting A has no shared attendees, slightly more keyword density.
    let no_shared = env.create_indexed_meeting(
        "General Architecture",
        "",
        &[(
            "Telemetry pipeline telemetry pipeline latency budget.",
            10_000,
            15_000,
        )],
        &[("Bob", "bob@example.com")],
        false,
    );
    // Meeting B shares an attendee with the current meeting.
    let shared = env.create_indexed_meeting(
        "Sync with Alice",
        "",
        &[(
            "Telemetry pipeline latency budget was approved.",
            20_000,
            25_000,
        )],
        &[("Alice", "alice@example.com")],
        false,
    );
    let current = env.create_indexed_meeting(
        "Follow-up with Alice",
        "",
        &[],
        &[("Alice", "alice@example.com")],
        false,
    );

    let mut engine = CopilotEngine::new(&current.id);
    let t0 = Instant::now();
    engine.observe_segment(
        &env.store,
        &final_seg(
            &current.id,
            "s1",
            1_000,
            "Let us revisit the telemetry pipeline latency budget.",
        ),
        t0,
    );

    let ctx = engine
        .tick_recall(&env.store, t0)
        .unwrap()
        .expect("expected cards");
    assert_eq!(ctx.cards.len(), 2);
    assert_eq!(ctx.cards[0].citation.meeting_id, shared.id);
    assert_eq!(ctx.cards[0].shared_attendees, 1);
    assert_eq!(ctx.cards[1].citation.meeting_id, no_shared.id);
    assert_eq!(ctx.cards[1].shared_attendees, 0);
}

#[test]
fn recall_respects_interval_new_text_disabled_and_keeps_cards_on_empty() {
    let env = TestEnv::new();
    let _past = env.create_indexed_meeting(
        "Billing Review",
        "",
        &[(
            "Stripe webhook retries caused duplicate invoices last month.",
            15_000,
            20_000,
        )],
        &[],
        false,
    );
    let current = env.create_indexed_meeting("Live Call", "", &[], &[], false);

    let mut engine = CopilotEngine::new(&current.id);
    let t0 = Instant::now();

    // Disabled -> no recall.
    env.set_copilot_enabled(false);
    engine.observe_segment(
        &env.store,
        &final_seg(&current.id, "s0", 1_000, "Stripe webhook retries"),
        t0,
    );
    assert!(engine.tick_recall(&env.store, t0).unwrap().is_none());

    // Enable and advance past settings refresh interval.
    env.set_copilot_enabled(true);
    let t1 = t0 + SETTINGS_REFRESH_INTERVAL;
    // Still no new text since enabling -> no recall.
    assert!(engine.tick_recall(&env.store, t1).unwrap().is_none());

    // Feed matching text -> recall runs and produces a card.
    engine.observe_segment(
        &env.store,
        &final_seg(
            &current.id,
            "s1",
            2_000,
            "Remember those stripe webhook retries and duplicate invoices.",
        ),
        t1,
    );
    let first = engine
        .tick_recall(&env.store, t1)
        .unwrap()
        .expect("first recall should emit");
    assert_eq!(first.cards.len(), 1);

    // Without new text, even after 45 s -> no recall.
    let t2 = t1 + Duration::from_secs(COPILOT_RECALL_INTERVAL_SECS);
    assert!(engine.tick_recall(&env.store, t2).unwrap().is_none());

    // With new text, but before 45 s -> no recall.
    let t_early = t1 + Duration::from_secs(COPILOT_RECALL_INTERVAL_SECS - 1);
    engine.observe_segment(
        &env.store,
        &final_seg(
            &current.id,
            "s2",
            10_000,
            "Unrelated xylophone astrophysics conversation.",
        ),
        t_early,
    );
    assert!(engine.tick_recall(&env.store, t_early).unwrap().is_none());

    // After 45 s, query finds nothing -> returns None AND keeps previously shown cards.
    // Flush the window with unrelated words so only non-matching terms are queried.
    for i in 0..WINDOW_MAX_SEGMENTS {
        engine.observe_segment(
            &env.store,
            &final_seg(
                &current.id,
                &format!("u-{i}"),
                20_000 + i as i64,
                "xylophone astrophysics kaleidoscope",
            ),
            t2,
        );
    }
    assert!(engine.tick_recall(&env.store, t2).unwrap().is_none());
    assert_eq!(engine.latest_cards(), first.cards.as_slice());
}

#[test]
fn recall_window_stays_bounded_and_fts_syntax_never_breaks_query() {
    let env = TestEnv::new();
    let _past = env.create_indexed_meeting(
        "Database Indexing",
        "",
        &[(
            "Postgres vacuum freeze improved checkpoint latency.",
            3_000,
            7_000,
        )],
        &[],
        false,
    );
    let current = env.create_indexed_meeting("Long Call", "", &[], &[], false);

    let mut engine = CopilotEngine::new(&current.id);
    let t0 = Instant::now();

    for i in 0..2_500 {
        let seg = final_seg(
            &current.id,
            &format!("seg-{i}"),
            i * 1_000,
            "\"postgres\"* NEAR/5 -vacuum (freeze) OR NOT checkpoint^2",
        );
        engine.observe_segment(&env.store, &seg, t0);
    }

    assert_eq!(engine.window_len(), WINDOW_MAX_SEGMENTS);
    let ctx = engine
        .tick_recall(&env.store, t0)
        .unwrap()
        .expect("safe FTS query should succeed and match");
    assert_eq!(ctx.cards.len(), 1);
    assert!(ctx.cards[0].citation.meeting_title == "Database Indexing");
}

// ---------------------------------------------------------------- storage-dependent (phase3-storage)

#[test]
fn prepare_agenda_claims_event_agenda_or_seeds_from_notes() {
    let env = TestEnv::new();
    let event = CalendarEvent {
        id: "evt-1".into(),
        series_id: None,
        title: "Product Sync".into(),
        starts_at: "2026-12-24T10:00:00Z".into(),
        ends_at: "2026-12-24T10:30:00Z".into(),
        calendar_name: "Work".into(),
        attendees: Vec::new(),
        join_service: None,
        join_url: None,
        notes: Some("- Review roadmap\n- Confirm launch date".into()),
    };

    // Case 1: event has no items yet -> seeds from event notes onto the meeting.
    let m1 = env
        .store
        .create_meeting(Some("Product Sync"), MeetingStatus::Recording)
        .unwrap();
    prepare_agenda(&env.store, &m1.id, Some(&event)).unwrap();
    let items = env
        .store
        .agenda_items(&AgendaOwner::Meeting {
            meeting_id: m1.id.clone(),
        })
        .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].text, "Review roadmap");
    assert_eq!(items[1].text, "Confirm launch date");

    // Case 2: event already has user-edited items -> claimed instead of re-seeded.
    let event_owner = AgendaOwner::Event {
        event_id: "evt-2".into(),
    };
    env.store
        .add_agenda_item(&event_owner, "Custom topic", AgendaSource::User)
        .unwrap();
    let mut event2 = event;
    event2.id = "evt-2".into();
    let m2 = env
        .store
        .create_meeting(Some("Product Sync 2"), MeetingStatus::Recording)
        .unwrap();
    prepare_agenda(&env.store, &m2.id, Some(&event2)).unwrap();
    let claimed = env
        .store
        .agenda_items(&AgendaOwner::Meeting {
            meeting_id: m2.id.clone(),
        })
        .unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(claimed[0].text, "Custom topic");
}

#[test]
fn action_marker_creates_updates_and_deletes_commitment() {
    let env = TestEnv::new();
    let meeting = env
        .store
        .create_meeting(Some("Sync"), MeetingStatus::Recording)
        .unwrap();

    let marker = env
        .store
        .create_marker(&meeting.id, MarkerKind::Action, 12_000, "Send proposal")
        .unwrap();
    assert!(marker.commitment_id.is_some());

    let commitments = env
        .store
        .list_commitments(&CommitmentFilter {
            meeting_id: Some(meeting.id.clone()),
            status: None,
        })
        .unwrap();
    assert_eq!(commitments.len(), 1);
    assert_eq!(commitments[0].text, "Send proposal");

    let updated = env
        .store
        .update_marker(&marker.id, "Send revised proposal")
        .unwrap();
    assert_eq!(updated.text, "Send revised proposal");
    let commitments = env
        .store
        .list_commitments(&CommitmentFilter {
            meeting_id: Some(meeting.id.clone()),
            status: None,
        })
        .unwrap();
    assert_eq!(commitments[0].text, "Send revised proposal");

    env.store.delete_marker(&marker.id).unwrap();
    let commitments = env
        .store
        .list_commitments(&CommitmentFilter {
            meeting_id: Some(meeting.id.clone()),
            status: None,
        })
        .unwrap();
    assert!(commitments.is_empty());
}
