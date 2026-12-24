//! Finds the address that joins a call. Owned by `spaces-join-calendar`.
//!
//! The address comes from an invitation anyone can send, so it is never trusted: HTTPS only, a
//! fixed list of hosts and paths, and it is opened only when the user asks.

use crate::contracts::{AppError, AppResult, JoinService};

/// The first join address in the event's URL, then its location, then its notes.
pub(crate) fn find(
    _url: Option<&str>,
    _location: Option<&str>,
    _notes: Option<&str>,
) -> Option<(JoinService, String)> {
    None
}

/// Opens a join address in the app or browser macOS uses for it. Checks it again first.
pub(crate) fn open(_url: &str) -> AppResult<()> {
    Err(AppError::NotImplemented("join_meeting".into()))
}
