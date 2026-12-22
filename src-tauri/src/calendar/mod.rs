//! macOS Calendar through EventKit, and briefs for upcoming meetings. Owned by
//! `calendar-briefs`.
//!
//! The public signatures below are the contract.

mod brief;
mod eventkit;
mod schedule;
mod watcher;

use chrono::{DateTime, Utc};

use crate::{
    contracts::{AppResult, BoxFuture, CalendarEvent, MeetingBrief, PermissionState},
    storage::Store,
};

pub use schedule::BriefSchedule;
pub use watcher::CalendarWatcher;

/// Without prompting. Write-only access counts as `Denied`: events cannot be read with it.
pub fn permission() -> PermissionState {
    eventkit::permission()
}

pub fn request_permission() -> BoxFuture<'static, AppResult<PermissionState>> {
    eventkit::request_permission()
}

/// Timed events overlapping the range, by start time. Leaves out all-day, cancelled and
/// declined ones. `CalendarDenied` without access. Blocking.
pub fn events_between(from: DateTime<Utc>, to: DateTime<Utc>) -> AppResult<Vec<CalendarEvent>> {
    eventkit::events_between(from, to)
}

/// Finds past meetings from the same series, with shared attendees, or with a similar
/// title, and the commitments still open from them.
pub fn build_brief(store: &Store, event: &CalendarEvent) -> AppResult<MeetingBrief> {
    brief::build_brief(store, event)
}

impl Store {
    /// Records which event a meeting came from and who was invited, then syncs the
    /// frontmatter.
    pub fn link_event(&self, meeting_id: &str, event: &CalendarEvent) -> AppResult<()> {
        brief::link_event(self, meeting_id, event)
    }
}
