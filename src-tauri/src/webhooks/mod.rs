//! Outbound webhooks, signed with HMAC-SHA256. Owned by `recipes-webhooks`.
//!
//! Every delivery passes `privacy::check_webhook` first: a Local-Only meeting is never sent.
//! Requests use `privacy::http_client()` (no redirects, no proxy). Signing secrets and
//! header values live in the Keychain; the payload never carries audio, audio paths or the
//! transcript.
//!
//! The public signatures below are the contract.

pub mod commands;
mod deliver;
mod payload;
mod signing;
mod validate;

use tauri::AppHandle;

use crate::contracts::WebhookEvent;

#[allow(unused_imports)]
pub use signing::{sign, verify};

/// After notes are enhanced or a recipe finishes: sends to every enabled webhook subscribed
/// to `event`, in the background. Privacy is checked per webhook with no override; a
/// blocked send is logged as a `blocked` delivery. Never fails the caller.
pub fn dispatch_automatic(
    app: &AppHandle,
    event: WebhookEvent,
    meeting_id: &str,
    recipe_run_id: Option<&str>,
) {
    commands::dispatch_automatic(app, event, meeting_id, recipe_run_id);
}
