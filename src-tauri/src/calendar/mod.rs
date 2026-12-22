//! macOS Calendar through EventKit, and briefs for upcoming meetings. Owned by
//! `calendar-briefs`.
//!
//! The public signatures below are the contract. Bodies returning `NotImplemented` are
//! the Wave 0 baseline: they fail loudly and never return invented events.

use chrono::{DateTime, Utc};

use crate::{
    contracts::{AppError, AppResult, BoxFuture, CalendarEvent, MeetingBrief, PermissionState},
    storage::Store,
};

fn todo<T>(what: &str) -> AppResult<T> {
    Err(AppError::NotImplemented(format!("calendar: {what}")))
}

/// Without prompting. Write-only access counts as `Denied`: events cannot be read with it.
pub fn permission() -> PermissionState {
    PermissionState::Unknown
}

pub fn request_permission() -> BoxFuture<'static, AppResult<PermissionState>> {
    Box::pin(async { todo("request_permission") })
}

/// Timed events overlapping the range, by start time. Leaves out all-day, cancelled and
/// declined ones. `CalendarDenied` without access. Blocking.
pub fn events_between(_from: DateTime<Utc>, _to: DateTime<Utc>) -> AppResult<Vec<CalendarEvent>> {
    todo("events_between")
}

/// Calls back when the calendar database changes, until dropped. Must stay `Send + Sync`.
pub struct CalendarWatcher {}

impl CalendarWatcher {
    pub fn start(_on_change: Box<dyn Fn() + Send + Sync>) -> AppResult<Self> {
        todo("watcher")
    }
}

/// Decides when each brief is due. Pure: the caller supplies the time.
#[derive(Default)]
pub struct BriefSchedule {}

impl BriefSchedule {
    /// Replaces the known events. One already announced is not announced again unless its
    /// start time moved.
    pub fn set_events(&mut self, _events: Vec<CalendarEvent>) {}

    pub fn events(&self) -> &[CalendarEvent] {
        &[]
    }

    /// Events starting within `BRIEF_LEAD_MINUTES`, or started less than that long ago, that
    /// have not been announced. Marks them announced.
    pub fn take_due(&mut self, _now: DateTime<Utc>) -> Vec<CalendarEvent> {
        Vec::new()
    }

    /// When `take_due` will next have something.
    pub fn next_due(&self, _now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        None
    }
}

/// Finds past meetings from the same series, with shared attendees, or with a similar
/// title, and the commitments still open from them.
pub fn build_brief(_store: &Store, _event: &CalendarEvent) -> AppResult<MeetingBrief> {
    todo("build_brief")
}

impl Store {
    /// Records which event a meeting came from and who was invited, then syncs the
    /// frontmatter.
    pub fn link_event(&self, _meeting_id: &str, _event: &CalendarEvent) -> AppResult<()> {
        todo("link_event")
    }
}
