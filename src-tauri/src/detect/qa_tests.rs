//! QA-1 adversarial tests for Attack 4 (Detection state machine and event correlation).

use chrono::{DateTime, TimeDelta, Utc};

use crate::contracts::{
    AppError, CalendarEvent, DETECTION_COOLDOWN_MS, DETECTION_EVENT_LEAD_MS, DETECTION_GAP_MS,
    DETECTION_SNOOZE_MS, DETECTION_SUSTAIN_MS, DetectionClearReason,
};

use super::{
    correlate::pick_event,
    state::{DetectionState, Effect},
};

fn opened_id(effects: &[Effect]) -> Option<&str> {
    effects.iter().find_map(|e| match e {
        Effect::OpenPrompt { id, .. } => Some(id.as_str()),
        Effect::ClearPrompt { .. } => None,
    })
}

fn cleared(effects: &[Effect]) -> Option<(&str, DetectionClearReason)> {
    effects.iter().find_map(|e| match e {
        Effect::ClearPrompt { id, reason } => Some((id.as_str(), *reason)),
        Effect::OpenPrompt { .. } => None,
    })
}

/// Simulates the driver loop: fires any pending deadline <= `to` before applying the next event.
fn tick_until(sm: &mut DetectionState, to: u64, event_id: Option<&str>) -> Vec<Effect> {
    let mut effects = Vec::new();
    while let Some(deadline) = sm.next_deadline().filter(|&d| d <= to) {
        effects.extend(sm.tick(deadline, event_id));
    }
    effects
}

#[test]
fn qa_attack4_flapping_microphone_every_500ms_for_10s() {
    let mut sm = DetectionState::new(true, false);
    let mut all_effects = Vec::new();

    // On/off every 500 ms for 10 s (20 transitions). Every off-gap is 500 ms < DETECTION_GAP_MS (2000 ms),
    // so it forms a single continuous stretch and must prompt at most once (exactly once, never flapping).
    for step in 0..20u64 {
        let t = step * 500;
        all_effects.extend(tick_until(&mut sm, t, None));
        let running = step % 2 == 0;
        all_effects.extend(sm.mic_running(t, running, None));
    }
    all_effects.extend(tick_until(&mut sm, 10_000, None));

    let opens: Vec<_> = all_effects
        .iter()
        .filter(|e| matches!(e, Effect::OpenPrompt { .. }))
        .collect();
    let clears: Vec<_> = all_effects
        .iter()
        .filter(|e| matches!(e, Effect::ClearPrompt { .. }))
        .collect();
    assert_eq!(opens.len(), 1, "expected exactly 1 prompt: {all_effects:?}");
    assert_eq!(
        clears.len(),
        0,
        "no MicIdle clear during 500ms flaps: {all_effects:?}"
    );
}

#[test]
fn qa_attack4_sustain_exact_and_one_ms_less() {
    let mut sm = DetectionState::new(true, false);
    assert!(sm.mic_running(500, true, None).is_empty());
    assert_eq!(sm.next_deadline(), Some(500 + DETECTION_SUSTAIN_MS));

    // One millisecond less than DETECTION_SUSTAIN_MS: no prompt.
    assert!(sm.tick(500 + DETECTION_SUSTAIN_MS - 1, None).is_empty());
    assert_eq!(sm.open_prompt_id(), None);

    // Exactly DETECTION_SUSTAIN_MS: prompt opens with started_at_ms == 500.
    let effects = sm.tick(500 + DETECTION_SUSTAIN_MS, None);
    assert!(matches!(
        effects.as_slice(),
        [Effect::OpenPrompt {
            started_at_ms: 500,
            ..
        }]
    ));
}

#[test]
fn qa_attack4_gap_minus_one_exact_and_plus_one() {
    // 1. Gap of DETECTION_GAP_MS - 1: continues same stretch.
    let mut sm = DetectionState::new(true, false);
    sm.mic_running(0, true, None);
    sm.mic_running(1_000, false, None);
    assert!(sm.tick(1_000 + DETECTION_GAP_MS - 1, None).is_empty());
    sm.mic_running(1_000 + DETECTION_GAP_MS - 1, true, None);
    let effects = sm.tick(DETECTION_SUSTAIN_MS, None);
    assert!(matches!(
        effects.as_slice(),
        [Effect::OpenPrompt {
            started_at_ms: 0,
            ..
        }]
    ));

    // 2. Gap of exactly DETECTION_GAP_MS: ends stretch; new stretch starts on resume.
    let mut sm = DetectionState::new(true, false);
    sm.mic_running(0, true, None);
    sm.mic_running(1_000, false, None);
    let resumed = 1_000 + DETECTION_GAP_MS;
    sm.mic_running(resumed, true, None);
    assert!(sm.tick(resumed + DETECTION_SUSTAIN_MS - 1, None).is_empty());
    let effects = sm.tick(resumed + DETECTION_SUSTAIN_MS, None);
    assert!(matches!(
        effects.as_slice(),
        [Effect::OpenPrompt { started_at_ms, .. }] if *started_at_ms == resumed
    ));

    // 3. Gap of DETECTION_GAP_MS + 1: ends stretch; clears open prompt if one was open.
    let mut sm = DetectionState::new(true, false);
    sm.mic_running(0, true, None);
    let id = opened_id(&sm.tick(DETECTION_SUSTAIN_MS, None))
        .unwrap()
        .to_owned();
    sm.mic_running(5_000, false, None);
    assert!(sm.tick(5_000 + DETECTION_GAP_MS - 1, None).is_empty());
    let effects = sm.tick(5_000 + DETECTION_GAP_MS + 1, None);
    assert_eq!(
        cleared(&effects),
        Some((id.as_str(), DetectionClearReason::MicIdle))
    );
}

#[test]
fn qa_attack4_recording_mid_stretch_stop_and_10s_cooldown_edge() {
    // Recording starts mid-stretch (before sustain), then stops while mic stays running.
    let mut sm = DetectionState::new(true, false);
    sm.mic_running(0, true, None);
    assert!(sm.recording_started(2_000).is_empty());
    assert!(sm.tick(10_000, None).is_empty());
    assert!(sm.recording_stopped(10_000).is_empty());

    // 1 ms before 10s cooldown ends: still suppressed.
    assert!(sm.tick(10_000 + DETECTION_COOLDOWN_MS - 1, None).is_empty());
    // Exactly at 10s cooldown edge: spanning stretch is marked dismissed, no prompt.
    assert!(sm.tick(10_000 + DETECTION_COOLDOWN_MS, None).is_empty());
    assert!(sm.tick(60_000, None).is_empty());
    assert_eq!(sm.next_deadline(), None);

    // Separate scenario: mic stops when recording stops, then a fresh stretch starts
    // at 1 ms before cooldown end (suppressed) vs exactly at cooldown end (allowed).
    let mut sm2 = DetectionState::new(true, false);
    sm2.mic_running(0, true, None);
    sm2.recording_started(1_000);
    sm2.recording_stopped(10_000);
    sm2.mic_running(10_000, false, None);
    sm2.tick(10_000 + DETECTION_GAP_MS, None);

    // Starting at exact cooldown boundary (20_000): cooldown expires first, new stretch prompts.
    let edge = 10_000 + DETECTION_COOLDOWN_MS;
    sm2.mic_running(edge, true, None);
    assert!(sm2.tick(edge + DETECTION_SUSTAIN_MS - 1, None).is_empty());
    assert!(opened_id(&sm2.tick(edge + DETECTION_SUSTAIN_MS, None)).is_some());
}

#[test]
fn qa_attack4_snooze_expiry_while_mic_running_and_dismiss_then_new_stretch() {
    let mut sm = DetectionState::new(true, false);
    sm.mic_running(0, true, None);
    let first_id = opened_id(&sm.tick(DETECTION_SUSTAIN_MS, None))
        .unwrap()
        .to_owned();

    // Snooze while mic keeps running continuously.
    let snooze_at = 4_000;
    let (effects, res) = sm.snooze(snooze_at, &first_id);
    assert!(res.is_ok());
    assert_eq!(
        cleared(&effects),
        Some((first_id.as_str(), DetectionClearReason::Snoozed))
    );
    let expiry = snooze_at + DETECTION_SNOOZE_MS;
    assert_eq!(sm.next_deadline(), Some(expiry));
    assert!(sm.tick(expiry - 1, None).is_empty());

    // At snooze expiry, mic is still running -> opens a new prompt with a new ID.
    let effects = sm.tick(expiry, None);
    let second_id = opened_id(&effects)
        .expect("should re-prompt when snooze expires while mic still runs")
        .to_owned();
    assert_ne!(second_id, first_id);

    // Dismiss it: stays silent for the rest of this stretch.
    let (effects, res) = sm.dismiss(expiry + 1_000, &second_id);
    assert!(res.is_ok());
    assert_eq!(
        cleared(&effects),
        Some((second_id.as_str(), DetectionClearReason::Dismissed))
    );
    assert!(sm.tick(expiry + 100_000, None).is_empty());

    // Mic goes idle past gap, then a new stretch begins -> prompts again.
    let idle_at = expiry + 110_000;
    sm.mic_running(idle_at, false, None);
    sm.tick(idle_at + DETECTION_GAP_MS, None);
    let next_start = idle_at + DETECTION_GAP_MS + 1_000;
    sm.mic_running(next_start, true, None);
    let effects = sm.tick(next_start + DETECTION_SUSTAIN_MS, None);
    let third_id = opened_id(&effects)
        .expect("new stretch after dismiss must prompt")
        .to_owned();
    assert_ne!(third_id, second_id);
}

#[test]
fn qa_attack4_disable_mid_stretch_and_wrong_id() {
    // Disabling detection mid-stretch (before sustain) drops the stretch and schedules nothing.
    let mut sm = DetectionState::new(true, false);
    sm.mic_running(0, true, None);
    assert!(sm.next_deadline().is_some());
    let effects = sm.set_enabled(1_500, false);
    assert!(effects.is_empty());
    assert_eq!(sm.next_deadline(), None);
    assert!(sm.tick(10_000, None).is_empty());

    // Re-enabling starts fresh (old pre-disable stretch does not carry over).
    assert!(sm.set_enabled(10_000, true).is_empty());
    assert_eq!(sm.next_deadline(), None);

    // Wrong id on dismiss / snooze returns NotFound both when closed and when open.
    assert!(matches!(
        sm.dismiss(10_000, "wrong"),
        (_, Err(AppError::NotFound(_)))
    ));
    assert!(matches!(
        sm.snooze(10_000, "wrong"),
        (_, Err(AppError::NotFound(_)))
    ));

    sm.mic_running(11_000, true, None);
    let open_id = opened_id(&sm.tick(11_000 + DETECTION_SUSTAIN_MS, None))
        .unwrap()
        .to_owned();
    assert!(matches!(
        sm.dismiss(15_000, "not-the-open-id"),
        (_, Err(AppError::NotFound(_)))
    ));
    assert!(matches!(
        sm.snooze(15_000, "not-the-open-id"),
        (_, Err(AppError::NotFound(_)))
    ));
    assert_eq!(sm.open_prompt_id(), Some(open_id.as_str()));

    // Disabling while prompt is open clears it with Disabled.
    let effects = sm.set_enabled(16_000, false);
    assert_eq!(
        cleared(&effects),
        Some((open_id.as_str(), DetectionClearReason::Disabled))
    );
}

fn make_event(id: &str, start: DateTime<Utc>, end: DateTime<Utc>) -> CalendarEvent {
    CalendarEvent {
        id: id.into(),
        series_id: None,
        title: format!("Meeting {id}"),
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
fn qa_attack4_event_correlation_edges() {
    let now = DateTime::parse_from_rfc3339("2026-12-24T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let lead = TimeDelta::milliseconds(DETECTION_EVENT_LEAD_MS);

    // 1. Event that ended 1 s ago -> ignored.
    let ended_1s_ago = make_event(
        "ended-1s",
        now - TimeDelta::minutes(30),
        now - TimeDelta::seconds(1),
    );
    assert_eq!(pick_event(&[ended_1s_ago], now), None);

    // 2. Event starting in DETECTION_EVENT_LEAD_MS + 1 ms -> ignored.
    let too_far_1ms = make_event(
        "lead-plus-1ms",
        now + lead + TimeDelta::milliseconds(1),
        now + lead + TimeDelta::minutes(30),
    );
    assert_eq!(pick_event(&[too_far_1ms], now), None);

    // 3. Event starting in exactly DETECTION_EVENT_LEAD_MS -> matched.
    let exact_lead = make_event(
        "lead-exact",
        now + lead,
        now + lead + TimeDelta::minutes(30),
    );
    assert_eq!(
        pick_event(std::slice::from_ref(&exact_lead), now).map(|e| e.id),
        Some("lead-exact".into())
    );

    // 4. All-day events (8h exact and 24h) -> ignored; 7h59m59s -> matched.
    let all_day_8h = make_event(
        "all-day-8h",
        now - TimeDelta::hours(1),
        now + TimeDelta::hours(7),
    );
    let all_day_24h = make_event(
        "all-day-24h",
        now - TimeDelta::hours(2),
        now + TimeDelta::hours(22),
    );
    assert_eq!(
        pick_event(&[all_day_8h.clone(), all_day_24h.clone()], now),
        None
    );

    let just_under_8h = make_event(
        "under-8h",
        now - TimeDelta::hours(1),
        now + TimeDelta::hours(7) - TimeDelta::seconds(1),
    );
    assert_eq!(
        pick_event(&[all_day_8h, all_day_24h, just_under_8h], now).map(|e| e.id),
        Some("under-8h".into())
    );

    // 5. Overlapping events: latest start wins.
    let early_long = make_event(
        "early",
        now - TimeDelta::minutes(40),
        now + TimeDelta::minutes(50),
    );
    let mid = make_event(
        "mid",
        now - TimeDelta::minutes(5),
        now + TimeDelta::minutes(25),
    );
    let soon = make_event(
        "soon",
        now + TimeDelta::minutes(2),
        now + TimeDelta::minutes(32),
    );
    assert_eq!(
        pick_event(&[early_long, soon, mid], now).map(|e| e.id),
        Some("soon".into())
    );
}
