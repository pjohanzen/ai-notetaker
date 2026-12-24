//! macOS Calendar through EventKit, and briefs for upcoming meetings. Owned by the
//! architect since Phase 3.
//!
//! The public signatures below are the contract.

mod brief;
mod eventkit;
pub(crate) mod join;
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

/// As `build_brief`, for a process other than the app (the MCP server): quotes notes from
/// the search index instead of the vault files, and leaves out Local-Only meetings unless
/// `include_local_only`.
pub fn build_index_brief(
    store: &Store,
    event: &CalendarEvent,
    include_local_only: bool,
) -> AppResult<MeetingBrief> {
    brief::build_brief_from(
        store,
        event,
        brief::ExcerptSource::Index,
        include_local_only,
    )
}

impl Store {
    /// Records which event a meeting came from and who was invited, then syncs the
    /// frontmatter.
    pub fn link_event(&self, meeting_id: &str, event: &CalendarEvent) -> AppResult<()> {
        brief::link_event(self, meeting_id, event)
    }
}
