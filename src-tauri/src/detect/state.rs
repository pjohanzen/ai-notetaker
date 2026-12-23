//! Pure, deterministic state machine for passive meeting detection.
//!
//! Time is passed in as monotonic milliseconds (`u64`), so every transition and deadline can
//! be tested without a wall clock or Core Audio.

use std::collections::VecDeque;

use crate::contracts::{
    AppError, AppResult, DETECTION_COOLDOWN_MS, DETECTION_GAP_MS, DETECTION_SNOOZE_MS,
    DETECTION_SUSTAIN_MS, DetectionClearReason,
};

/// Bounded history of dismissed calendar event IDs so memory stays constant.
const MAX_DISMISSED_EVENTS: usize = 64;

/// Side effects emitted by the state machine for the driver to apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    OpenPrompt {
        id: String,
        started_at_ms: u64,
    },
    ClearPrompt {
        id: String,
        reason: DetectionClearReason,
    },
}

#[derive(Debug, Clone)]
struct Stretch {
    started_at_ms: u64,
    /// When the microphone most recently became idle within this stretch.
    idle_since_ms: Option<u64>,
    /// True once dismissed, suppressed by a dismissed event, or spanning our own stop.
    dismissed: bool,
}

#[derive(Debug, Clone)]
struct OpenPrompt {
    id: String,
    event_id: Option<String>,
}

/// Pure detection state machine.
pub struct DetectionState {
    enabled: bool,
    our_recording: bool,
    stretch: Option<Stretch>,
    open_prompt: Option<OpenPrompt>,
    cooldown_until_ms: Option<u64>,
    snoozed_until_ms: Option<u64>,
    dismissed_events: VecDeque<String>,
}

impl DetectionState {
    pub fn new(enabled: bool, our_recording: bool) -> Self {
        Self {
            enabled,
            our_recording,
            stretch: None,
            open_prompt: None,
            cooldown_until_ms: None,
            snoozed_until_ms: None,
            dismissed_events: VecDeque::new(),
        }
    }

    #[cfg(test)]
    pub fn open_prompt_id(&self) -> Option<&str> {
        self.open_prompt.as_ref().map(|p| p.id.as_str())
    }

    /// Next monotonic timestamp (ms) when `tick` must be called, or `None` when idle.
    pub fn next_deadline(&self) -> Option<u64> {
        if !self.enabled {
            return None;
        }
        let stretch = self.stretch.as_ref()?;
        if let Some(idle_since) = stretch.idle_since_ms {
            return Some(idle_since.saturating_add(DETECTION_GAP_MS));
        }
        if stretch.dismissed || self.open_prompt.is_some() || self.our_recording {
            return None;
        }
        // If a post-recording cooldown is active while a stretch is running, wake up when
        // the cooldown ends so we can mark that spanning stretch dismissed.
        if let Some(cooldown_until) = self.cooldown_until_ms {
            return Some(cooldown_until);
        }
        let sustain_at = stretch.started_at_ms.saturating_add(DETECTION_SUSTAIN_MS);
        let ready_at = match self.snoozed_until_ms {
            Some(snoozed_until) => sustain_at.max(snoozed_until),
            None => sustain_at,
        };
        Some(ready_at)
    }

    /// Microphone running state changed (or initial state reported).
    pub fn mic_running(
        &mut self,
        now_ms: u64,
        running: bool,
        matched_event_id: Option<&str>,
    ) -> Vec<Effect> {
        let mut effects = Vec::new();
        if !self.enabled {
            return effects;
        }
        self.advance_timers(now_ms, &mut effects);

        if running {
            match &mut self.stretch {
                Some(stretch) => {
                    // Gap was already expired above if >= DETECTION_GAP_MS, so any
                    // remaining `idle_since_ms` is shorter than the gap and continues the
                    // same stretch.
                    stretch.idle_since_ms = None;
                }
                None => {
                    self.stretch = Some(Stretch {
                        started_at_ms: now_ms,
                        idle_since_ms: None,
                        dismissed: false,
                    });
                }
            }
        } else if let Some(stretch) = &mut self.stretch
            && stretch.idle_since_ms.is_none()
        {
            stretch.idle_since_ms = Some(now_ms);
        }

        self.maybe_open_prompt(now_ms, matched_event_id, &mut effects);
        effects
    }

    /// This app started recording.
    pub fn recording_started(&mut self, now_ms: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.advance_timers(now_ms, &mut effects);
        self.our_recording = true;
        self.cooldown_until_ms = None;
        if let Some(prompt) = self.open_prompt.take() {
            effects.push(Effect::ClearPrompt {
                id: prompt.id,
                reason: DetectionClearReason::Recording,
            });
        }
        effects
    }

    /// This app stopped recording.
    pub fn recording_stopped(&mut self, now_ms: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        self.advance_timers(now_ms, &mut effects);
        self.our_recording = false;
        self.cooldown_until_ms = Some(now_ms.saturating_add(DETECTION_COOLDOWN_MS));
        effects
    }

    /// Advances timers to `now_ms` and opens or clears a prompt as needed.
    pub fn tick(&mut self, now_ms: u64, matched_event_id: Option<&str>) -> Vec<Effect> {
        let mut effects = Vec::new();
        if !self.enabled {
            return effects;
        }
        self.advance_timers(now_ms, &mut effects);
        self.maybe_open_prompt(now_ms, matched_event_id, &mut effects);
        effects
    }

    /// Dismisses the open prompt for the rest of this stretch and for its matched calendar event.
    ///
    /// The effects come back with the result, also on `NotFound`: catching up on the clock may
    /// itself have closed the prompt (the microphone went idle), and the UI must hear of that.
    pub fn dismiss(&mut self, now_ms: u64, id: &str) -> (Vec<Effect>, AppResult<()>) {
        let mut effects = Vec::new();
        self.advance_timers(now_ms, &mut effects);
        let Some(prompt) = self.take_prompt(id) else {
            return (effects, Err(prompt_not_found()));
        };
        if let Some(stretch) = &mut self.stretch {
            stretch.dismissed = true;
        }
        if let Some(event_id) = prompt.event_id {
            self.record_dismissed_event(event_id);
        }
        effects.push(Effect::ClearPrompt {
            id: prompt.id,
            reason: DetectionClearReason::Dismissed,
        });
        (effects, Ok(()))
    }

    /// Snoozes detection for `DETECTION_SNOOZE_MS`. Effects come back as with [`Self::dismiss`].
    pub fn snooze(&mut self, now_ms: u64, id: &str) -> (Vec<Effect>, AppResult<()>) {
        let mut effects = Vec::new();
        self.advance_timers(now_ms, &mut effects);
        let Some(prompt) = self.take_prompt(id) else {
            return (effects, Err(prompt_not_found()));
        };
        self.snoozed_until_ms = Some(now_ms.saturating_add(DETECTION_SNOOZE_MS));
        effects.push(Effect::ClearPrompt {
            id: prompt.id,
            reason: DetectionClearReason::Snoozed,
        });
        (effects, Ok(()))
    }

    /// Takes the open prompt when it is the one named.
    fn take_prompt(&mut self, id: &str) -> Option<OpenPrompt> {
        if self
            .open_prompt
            .as_ref()
            .is_some_and(|prompt| prompt.id == id)
        {
            self.open_prompt.take()
        } else {
            None
        }
    }

    /// Turns detection on or off. Turning it off clears an open prompt and forgets the stretch.
    pub fn set_enabled(&mut self, now_ms: u64, enabled: bool) -> Vec<Effect> {
        let mut effects = Vec::new();
        if self.enabled == enabled {
            return effects;
        }
        self.advance_timers(now_ms, &mut effects);
        self.enabled = enabled;
        if !enabled {
            self.stretch = None;
            if let Some(prompt) = self.open_prompt.take() {
                effects.push(Effect::ClearPrompt {
                    id: prompt.id,
                    reason: DetectionClearReason::Disabled,
                });
            }
        }
        effects
    }

    fn advance_timers(&mut self, now_ms: u64, effects: &mut Vec<Effect>) {
        // 1. Expire an idle gap first so a stretch that already ended before cooldown expiry
        //    is cleared before we check whether a stretch spans the cooldown.
        if let Some(stretch) = &self.stretch
            && let Some(idle_since) = stretch.idle_since_ms
            && now_ms >= idle_since.saturating_add(DETECTION_GAP_MS)
        {
            self.stretch = None;
            if let Some(prompt) = self.open_prompt.take() {
                effects.push(Effect::ClearPrompt {
                    id: prompt.id,
                    reason: DetectionClearReason::MicIdle,
                });
            }
        }

        // 2. Expire post-recording cooldown. Any stretch still going when the cooldown ends
        //    counts as dismissed: it is the meeting the user just recorded.
        if let Some(until) = self.cooldown_until_ms
            && now_ms >= until
        {
            self.cooldown_until_ms = None;
            if let Some(stretch) = &mut self.stretch {
                stretch.dismissed = true;
            }
        }

        // 3. Expire snooze.
        if let Some(until) = self.snoozed_until_ms
            && now_ms >= until
        {
            self.snoozed_until_ms = None;
        }
    }

    fn maybe_open_prompt(
        &mut self,
        now_ms: u64,
        matched_event_id: Option<&str>,
        effects: &mut Vec<Effect>,
    ) {
        if !self.enabled
            || self.our_recording
            || self.open_prompt.is_some()
            || self.cooldown_until_ms.is_some()
            || self.snoozed_until_ms.is_some()
        {
            return;
        }
        let Some(stretch) = &self.stretch else {
            return;
        };
        if stretch.dismissed || stretch.idle_since_ms.is_some() {
            return;
        }
        if now_ms < stretch.started_at_ms.saturating_add(DETECTION_SUSTAIN_MS) {
            return;
        }
        let started_at_ms = stretch.started_at_ms;
        if matched_event_id.is_some_and(|event_id| self.is_event_dismissed(event_id)) {
            // The user already said no to this meeting.
            if let Some(stretch) = &mut self.stretch {
                stretch.dismissed = true;
            }
            return;
        }
        let id = uuid::Uuid::new_v4().to_string();
        self.open_prompt = Some(OpenPrompt {
            id: id.clone(),
            event_id: matched_event_id.map(str::to_owned),
        });
        effects.push(Effect::OpenPrompt { id, started_at_ms });
    }

    fn is_event_dismissed(&self, event_id: &str) -> bool {
        self.dismissed_events.iter().any(|id| id == event_id)
    }

    fn record_dismissed_event(&mut self, event_id: String) {
        if self.is_event_dismissed(&event_id) {
            return;
        }
        if self.dismissed_events.len() >= MAX_DISMISSED_EVENTS {
            self.dismissed_events.pop_front();
        }
        self.dismissed_events.push_back(event_id);
    }
}

fn prompt_not_found() -> AppError {
    AppError::NotFound("That meeting prompt is no longer open.".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened_id(effects: &[Effect]) -> Option<&str> {
        effects.iter().find_map(|effect| match effect {
            Effect::OpenPrompt { id, .. } => Some(id.as_str()),
            Effect::ClearPrompt { .. } => None,
        })
    }

    fn cleared(effects: &[Effect]) -> Option<(&str, DetectionClearReason)> {
        effects.iter().find_map(|effect| match effect {
            Effect::ClearPrompt { id, reason } => Some((id.as_str(), *reason)),
            Effect::OpenPrompt { .. } => None,
        })
    }

    #[test]
    fn opens_after_sustain_threshold_and_not_before() {
        let mut sm = DetectionState::new(true, false);
        assert!(sm.mic_running(1_000, true, None).is_empty());
        assert_eq!(sm.next_deadline(), Some(1_000 + DETECTION_SUSTAIN_MS));

        assert!(sm.tick(1_000 + DETECTION_SUSTAIN_MS - 1, None).is_empty());
        let effects = sm.tick(1_000 + DETECTION_SUSTAIN_MS, None);
        assert_eq!(effects.len(), 1);
        match &effects[0] {
            Effect::OpenPrompt { id, started_at_ms } => {
                assert!(!id.is_empty());
                assert_eq!(*started_at_ms, 1_000);
            }
            other => panic!("expected OpenPrompt, got {other:?}"),
        }
        assert_eq!(sm.next_deadline(), None);
    }

    #[test]
    fn gap_shorter_than_threshold_keeps_stretch_and_longer_ends_it() {
        let mut sm = DetectionState::new(true, false);
        assert!(sm.mic_running(0, true, None).is_empty());
        assert!(sm.mic_running(1_000, false, None).is_empty());
        assert_eq!(sm.next_deadline(), Some(1_000 + DETECTION_GAP_MS));

        // Resume before DETECTION_GAP_MS: stretch continues from t=0.
        assert!(
            sm.mic_running(1_000 + DETECTION_GAP_MS - 1, true, None)
                .is_empty()
        );
        let effects = sm.tick(DETECTION_SUSTAIN_MS, None);
        let prompt_id = opened_id(&effects).expect("prompt should open").to_owned();

        // Idle for >= DETECTION_GAP_MS clears the prompt with MicIdle.
        assert!(sm.mic_running(5_000, false, None).is_empty());
        assert!(sm.tick(5_000 + DETECTION_GAP_MS - 1, None).is_empty());
        let effects = sm.tick(5_000 + DETECTION_GAP_MS, None);
        assert_eq!(
            cleared(&effects),
            Some((prompt_id.as_str(), DetectionClearReason::MicIdle))
        );
        assert_eq!(sm.next_deadline(), None);
    }

    #[test]
    fn suppresses_while_recording_and_clears_open_prompt() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        let effects = sm.tick(DETECTION_SUSTAIN_MS, None);
        let prompt_id = opened_id(&effects).unwrap().to_owned();

        let effects = sm.recording_started(4_000);
        assert_eq!(
            cleared(&effects),
            Some((prompt_id.as_str(), DetectionClearReason::Recording))
        );

        // No prompt opens while our recording is active.
        assert!(sm.tick(20_000, None).is_empty());
        assert_eq!(sm.next_deadline(), None);
    }

    #[test]
    fn cooldown_blocks_prompts_and_spanning_stretch_counts_as_dismissed() {
        let mut sm = DetectionState::new(true, false);
        sm.recording_started(0);
        sm.mic_running(100, true, None);
        sm.recording_stopped(10_000);

        // During cooldown, no prompt opens even though mic has been running > sustain.
        assert!(sm.tick(10_000 + DETECTION_COOLDOWN_MS - 1, None).is_empty());

        // When cooldown ends, the stretch still going is marked dismissed.
        assert!(sm.tick(10_000 + DETECTION_COOLDOWN_MS, None).is_empty());
        assert!(sm.tick(30_000, None).is_empty());
        assert_eq!(sm.next_deadline(), None);

        // Once that stretch ends, a new stretch can prompt normally.
        sm.mic_running(31_000, false, None);
        sm.tick(31_000 + DETECTION_GAP_MS, None);
        sm.mic_running(40_000, true, None);
        let effects = sm.tick(40_000 + DETECTION_SUSTAIN_MS, None);
        assert!(opened_id(&effects).is_some());
    }

    #[test]
    fn new_stretch_after_cooldown_prompts_when_old_stretch_ended() {
        let mut sm = DetectionState::new(true, false);
        sm.recording_started(0);
        sm.mic_running(100, true, None);
        sm.recording_stopped(10_000);
        // Mic stops right as we stop recording; stretch ends well before cooldown expires.
        sm.mic_running(10_000, false, None);
        sm.tick(10_000 + DETECTION_GAP_MS, None);

        // After cooldown expires, a fresh meeting starts and prompts.
        let start = 10_000 + DETECTION_COOLDOWN_MS + 500;
        sm.mic_running(start, true, None);
        let effects = sm.tick(start + DETECTION_SUSTAIN_MS, None);
        assert!(opened_id(&effects).is_some());
    }

    #[test]
    fn dismiss_suppresses_stretch_and_same_event_in_later_stretch() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, Some("ev-1"));
        let effects = sm.tick(DETECTION_SUSTAIN_MS, Some("ev-1"));
        let prompt_id = opened_id(&effects).unwrap().to_owned();

        let (effects, result) = sm.dismiss(4_000, &prompt_id);
        assert!(result.is_ok());
        assert_eq!(
            cleared(&effects),
            Some((prompt_id.as_str(), DetectionClearReason::Dismissed))
        );

        // Still no prompt in the same stretch.
        assert!(sm.tick(10_000, Some("ev-1")).is_empty());

        // End stretch, start a new stretch for the same calendar event: still suppressed.
        sm.mic_running(11_000, false, Some("ev-1"));
        sm.tick(11_000 + DETECTION_GAP_MS, Some("ev-1"));
        sm.mic_running(20_000, true, Some("ev-1"));
        assert!(
            sm.tick(20_000 + DETECTION_SUSTAIN_MS, Some("ev-1"))
                .is_empty()
        );

        // A later stretch for a different calendar event prompts with a new id.
        sm.mic_running(25_000, false, Some("ev-1"));
        sm.tick(25_000 + DETECTION_GAP_MS, None);
        sm.mic_running(30_000, true, Some("ev-2"));
        let effects = sm.tick(30_000 + DETECTION_SUSTAIN_MS, Some("ev-2"));
        let new_id = opened_id(&effects).expect("different event should prompt");
        assert_ne!(new_id, prompt_id);
    }

    #[test]
    fn snooze_blocks_until_expiry_then_allows_prompts() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        let effects = sm.tick(DETECTION_SUSTAIN_MS, None);
        let prompt_id = opened_id(&effects).unwrap().to_owned();

        let snoozed_at = 5_000;
        let (effects, result) = sm.snooze(snoozed_at, &prompt_id);
        assert!(result.is_ok());
        assert_eq!(
            cleared(&effects),
            Some((prompt_id.as_str(), DetectionClearReason::Snoozed))
        );

        // Even a brand new stretch during snooze does not prompt.
        sm.mic_running(6_000, false, None);
        sm.tick(6_000 + DETECTION_GAP_MS, None);
        sm.mic_running(10_000, true, None);
        assert!(sm.tick(10_000 + DETECTION_SUSTAIN_MS, None).is_empty());
        assert!(
            sm.tick(snoozed_at + DETECTION_SNOOZE_MS - 1, None)
                .is_empty()
        );

        // Once snooze expires, the active sustained stretch prompts.
        let effects = sm.tick(snoozed_at + DETECTION_SNOOZE_MS, None);
        assert!(opened_id(&effects).is_some());
    }

    #[test]
    fn disabled_clears_open_prompt_and_ignores_mic() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        let effects = sm.tick(DETECTION_SUSTAIN_MS, None);
        let prompt_id = opened_id(&effects).unwrap().to_owned();

        let effects = sm.set_enabled(4_000, false);
        assert_eq!(
            cleared(&effects),
            Some((prompt_id.as_str(), DetectionClearReason::Disabled))
        );
        assert_eq!(sm.next_deadline(), None);
        assert!(sm.mic_running(5_000, true, None).is_empty());
        assert!(sm.tick(10_000, None).is_empty());
    }

    #[test]
    fn dismiss_and_snooze_with_wrong_id_return_not_found() {
        let mut sm = DetectionState::new(true, false);
        assert!(matches!(
            sm.dismiss(0, "missing"),
            (_, Err(AppError::NotFound(_)))
        ));
        assert!(matches!(
            sm.snooze(0, "missing"),
            (_, Err(AppError::NotFound(_)))
        ));

        sm.mic_running(0, true, None);
        let effects = sm.tick(DETECTION_SUSTAIN_MS, None);
        let prompt_id = opened_id(&effects).unwrap().to_owned();

        assert!(matches!(
            sm.dismiss(4_000, "wrong-id"),
            (_, Err(AppError::NotFound(_)))
        ));
        assert!(matches!(
            sm.snooze(4_000, "wrong-id"),
            (_, Err(AppError::NotFound(_)))
        ));
        // The real prompt is still open.
        assert_eq!(sm.open_prompt_id(), Some(prompt_id.as_str()));
    }

    /// Feeds microphone changes the way the driver does: any deadline that falls before the next
    /// change is ticked first. Returns every effect in order.
    fn drive(sm: &mut DetectionState, changes: &[(u64, bool)], until_ms: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        let catch_up = |sm: &mut DetectionState, effects: &mut Vec<Effect>, to: u64| {
            while let Some(deadline) = sm.next_deadline().filter(|deadline| *deadline <= to) {
                effects.extend(sm.tick(deadline, None));
            }
        };
        for &(at, running) in changes {
            catch_up(sm, &mut effects, at);
            effects.extend(sm.mic_running(at, running, None));
        }
        catch_up(sm, &mut effects, until_ms);
        effects
    }

    #[test]
    fn sustain_opens_at_exactly_the_threshold_and_not_a_millisecond_before() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        assert!(
            sm.mic_running(DETECTION_SUSTAIN_MS - 1, true, None)
                .is_empty()
        );
        assert!(sm.tick(DETECTION_SUSTAIN_MS - 1, None).is_empty());
        assert_eq!(sm.open_prompt_id(), None);
        assert!(opened_id(&sm.tick(DETECTION_SUSTAIN_MS, None)).is_some());
    }

    #[test]
    fn gap_one_millisecond_short_continues_the_stretch() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        sm.mic_running(1_000, false, None);
        assert!(sm.tick(1_000 + DETECTION_GAP_MS - 1, None).is_empty());
        sm.mic_running(1_000 + DETECTION_GAP_MS - 1, true, None);
        // Still the stretch from 0: the prompt is due at the sustain time, counted from 0.
        assert_eq!(sm.next_deadline(), Some(DETECTION_SUSTAIN_MS));
        let effects = sm.tick(DETECTION_SUSTAIN_MS, None);
        assert!(matches!(
            effects.as_slice(),
            [Effect::OpenPrompt {
                started_at_ms: 0,
                ..
            }]
        ));
    }

    #[test]
    fn gap_of_exactly_the_threshold_ends_the_stretch() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        sm.mic_running(1_000, false, None);
        let resumed = 1_000 + DETECTION_GAP_MS;
        sm.mic_running(resumed, true, None);
        assert_eq!(sm.next_deadline(), Some(resumed + DETECTION_SUSTAIN_MS));
        assert!(sm.tick(resumed + DETECTION_SUSTAIN_MS - 1, None).is_empty());
        let effects = sm.tick(resumed + DETECTION_SUSTAIN_MS, None);
        assert!(matches!(
            effects.as_slice(),
            [Effect::OpenPrompt { started_at_ms, .. }] if *started_at_ms == resumed
        ));
    }

    #[test]
    fn gap_one_millisecond_past_the_threshold_ends_the_stretch() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        sm.mic_running(1_000, false, None);
        let resumed = 1_000 + DETECTION_GAP_MS + 1;
        sm.mic_running(resumed, true, None);
        assert!(sm.tick(DETECTION_SUSTAIN_MS, None).is_empty());
        let effects = sm.tick(resumed + DETECTION_SUSTAIN_MS, None);
        assert!(matches!(
            effects.as_slice(),
            [Effect::OpenPrompt { started_at_ms, .. }] if *started_at_ms == resumed
        ));
    }

    #[test]
    fn microphone_flapping_every_half_second_for_ten_seconds_opens_at_most_one_prompt() {
        let mut sm = DetectionState::new(true, false);
        let changes: Vec<(u64, bool)> = (0..20u64).map(|i| (i * 500, i % 2 == 0)).collect();
        let effects = drive(&mut sm, &changes, 10_000);
        let opened = effects
            .iter()
            .filter(|effect| matches!(effect, Effect::OpenPrompt { .. }))
            .count();
        assert!(opened <= 1, "opened {opened} prompts: {effects:?}");
        // The breaks were all shorter than the gap: one stretch, so it did prompt, once.
        assert_eq!(opened, 1);
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::ClearPrompt { .. }))
        );
    }

    #[test]
    fn snooze_ending_while_the_microphone_still_runs_prompts_again() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        let first = opened_id(&sm.tick(DETECTION_SUSTAIN_MS, None))
            .map(str::to_owned)
            .unwrap_or_default();
        let snoozed_at = 5_000;
        let (_, result) = sm.snooze(snoozed_at, &first);
        assert!(result.is_ok());

        // The microphone never stops; the only deadline is the end of the snooze.
        let snooze_end = snoozed_at + DETECTION_SNOOZE_MS;
        assert_eq!(sm.next_deadline(), Some(snooze_end));
        assert!(sm.tick(snooze_end - 1, None).is_empty());
        let effects = sm.tick(snooze_end, None);
        let second = opened_id(&effects).expect("snooze over, still in a meeting");
        assert_ne!(second, first);
    }

    #[test]
    fn dismiss_at_the_moment_the_gap_ends_reports_the_idle_clear() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        let prompt_id = opened_id(&sm.tick(DETECTION_SUSTAIN_MS, None))
            .map(str::to_owned)
            .unwrap_or_default();
        sm.mic_running(5_000, false, None);

        let (effects, result) = sm.dismiss(5_000 + DETECTION_GAP_MS, &prompt_id);
        assert!(matches!(result, Err(AppError::NotFound(_))));
        // The prompt closed on its own just now: the caller must still pass that on.
        assert_eq!(
            effects,
            vec![Effect::ClearPrompt {
                id: prompt_id,
                reason: DetectionClearReason::MicIdle,
            }]
        );
        assert_eq!(sm.open_prompt_id(), None);
    }

    #[test]
    fn snooze_at_the_moment_the_gap_ends_reports_the_idle_clear() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        let prompt_id = opened_id(&sm.tick(DETECTION_SUSTAIN_MS, None))
            .map(str::to_owned)
            .unwrap_or_default();
        sm.mic_running(5_000, false, None);

        let (effects, result) = sm.snooze(5_000 + DETECTION_GAP_MS, &prompt_id);
        assert!(matches!(result, Err(AppError::NotFound(_))));
        assert_eq!(
            cleared(&effects),
            Some((prompt_id.as_str(), DetectionClearReason::MicIdle))
        );
    }

    #[test]
    fn dismiss_one_millisecond_before_the_gap_ends_dismisses() {
        let mut sm = DetectionState::new(true, false);
        sm.mic_running(0, true, None);
        let prompt_id = opened_id(&sm.tick(DETECTION_SUSTAIN_MS, None))
            .map(str::to_owned)
            .unwrap_or_default();
        sm.mic_running(5_000, false, None);

        let (effects, result) = sm.dismiss(5_000 + DETECTION_GAP_MS - 1, &prompt_id);
        assert!(result.is_ok());
        assert_eq!(
            cleared(&effects),
            Some((prompt_id.as_str(), DetectionClearReason::Dismissed))
        );
    }
}
