//! The quiet live co-pilot: agenda tracking, decision and action markers, and prior-context
//! recall. Owned by `live-copilot`.
//!
//! Everything here is local keyword work over SQLite: no network and no language model, so
//! it behaves the same in Local-Only mode. Recall runs at most every
//! `COPILOT_RECALL_INTERVAL_SECS`, only after new final transcript arrived, and only while
//! `Settings::copilot_enabled` is on. It never takes focus: it only emits events.
//!
//! The public signatures below are the contract. `session.rs` calls `start`, `observe` and
//! `stop`; `commands.rs` calls `prepare_agenda`; `lib.rs` manages a `CopilotHub`.

pub mod commands;

use std::sync::{Arc, Mutex};

use tauri::AppHandle;

use crate::{
    contracts::{AppError, AppResult, CalendarEvent, TranscriptSegment},
    storage::Store,
};

fn pending(what: &str) -> AppError {
    AppError::NotImplemented(format!("{what} (live-copilot)"))
}

/// The co-pilot of the recording in progress, for the commands. Managed by Tauri.
#[derive(Default)]
pub struct CopilotHub {
    #[expect(dead_code, reason = "Wave 0 skeleton: live-copilot fills this in")]
    live: Mutex<Option<LiveCopilot>>,
}

#[expect(dead_code, reason = "Wave 0 skeleton: live-copilot fills this in")]
impl CopilotHub {
    /// The running co-pilot, when a recording is in progress.
    pub fn current(&self) -> Option<LiveCopilot> {
        self.live
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }
}

/// One recording's co-pilot. Cheap to clone; every clone is the same co-pilot.
#[derive(Clone)]
pub struct LiveCopilot {
    #[expect(dead_code, reason = "Wave 0 skeleton: live-copilot fills this in")]
    meeting_id: Arc<str>,
}

impl LiveCopilot {
    #[expect(dead_code, reason = "Wave 0 skeleton: live-copilot fills this in")]
    pub fn meeting_id(&self) -> &str {
        &self.meeting_id
    }

    /// Hands over a stored final segment. Ignores interim ones. Never blocks or fails the
    /// transcript: when the co-pilot falls behind, it drops work, not segments.
    pub fn observe(&self, segment: &TranscriptSegment) {
        let _ = segment;
    }

    /// Ends recall and unregisters from the hub. Safe to call more than once.
    pub fn stop(&self) {}
}

/// When a recording starts: moves the calendar event's agenda to the meeting, or, when the
/// event has none, seeds it from the event's notes. Without an event, changes nothing.
pub fn prepare_agenda(
    store: &Store,
    meeting_id: &str,
    event: Option<&CalendarEvent>,
) -> AppResult<()> {
    let _ = (store, meeting_id, event);
    Err(pending("prepare_agenda"))
}

/// Starts the co-pilot of a recording and registers it with the `CopilotHub`.
pub fn start(app: &AppHandle, store: Arc<Store>, meeting_id: &str) -> AppResult<LiveCopilot> {
    let _ = (app, store, meeting_id);
    Err(pending("start"))
}
