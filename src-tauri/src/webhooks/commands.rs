//! Webhook commands. Owned by `recipes-webhooks`.

use tauri::{AppHandle, State};

use crate::{
    commands::AppState,
    contracts::{AppError, AppResult, Webhook, WebhookDelivery, WebhookDraft, WebhookSecret},
};

fn pending(what: &str) -> AppError {
    AppError::NotImplemented(format!("{what} (recipes-webhooks)"))
}

/// By name.
#[tauri::command(async)]
pub fn list_webhooks(state: State<'_, AppState>) -> AppResult<Vec<Webhook>> {
    let _ = state;
    Err(pending("list_webhooks"))
}

/// Generates the signing secret and returns it this once.
#[tauri::command(async)]
pub fn create_webhook(state: State<'_, AppState>, draft: WebhookDraft) -> AppResult<WebhookSecret> {
    let _ = (state, draft);
    Err(pending("create_webhook"))
}

#[tauri::command(async)]
pub fn update_webhook(
    state: State<'_, AppState>,
    id: String,
    draft: WebhookDraft,
) -> AppResult<Webhook> {
    let _ = (state, id, draft);
    Err(pending("update_webhook"))
}

/// Also removes its Keychain items and its delivery log.
#[tauri::command(async)]
pub fn delete_webhook(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let _ = (state, id);
    Err(pending("delete_webhook"))
}

/// The old secret stops working at once. Returns the new one this once.
#[tauri::command(async)]
pub fn rotate_webhook_secret(state: State<'_, AppState>, id: String) -> AppResult<WebhookSecret> {
    let _ = (state, id);
    Err(pending("rotate_webhook_secret"))
}

/// Sends the meeting's enhanced notes, or one recipe output when `recipe_run_id` is set.
/// `PrivacyLocked` for a Local-Only meeting, `CloudBlocked` in Local-Only mode unless
/// `allow_cloud` or the webhook is on this Mac; either is also logged as `blocked`.
/// Returns the delivery as it starts; `webhook-delivery` events report the rest.
#[tauri::command]
pub async fn send_webhook(
    app: AppHandle,
    state: State<'_, AppState>,
    webhook_id: String,
    meeting_id: String,
    recipe_run_id: Option<String>,
    allow_cloud: bool,
) -> AppResult<WebhookDelivery> {
    let _ = (
        app,
        state,
        webhook_id,
        meeting_id,
        recipe_run_id,
        allow_cloud,
    );
    Err(pending("send_webhook"))
}

/// A `test` event with no meeting content.
#[tauri::command]
pub async fn send_test_webhook(
    app: AppHandle,
    state: State<'_, AppState>,
    webhook_id: String,
) -> AppResult<WebhookDelivery> {
    let _ = (app, state, webhook_id);
    Err(pending("send_test_webhook"))
}

/// Sends the same delivery again, rebuilt from the meeting as it is now, with privacy
/// checked again.
#[tauri::command]
pub async fn retry_webhook_delivery(
    app: AppHandle,
    state: State<'_, AppState>,
    delivery_id: String,
    allow_cloud: bool,
) -> AppResult<WebhookDelivery> {
    let _ = (app, state, delivery_id, allow_cloud);
    Err(pending("retry_webhook_delivery"))
}

/// Newest first; every webhook's when `webhook_id` is null.
#[tauri::command(async)]
pub fn list_webhook_deliveries(
    state: State<'_, AppState>,
    webhook_id: Option<String>,
    limit: u32,
) -> AppResult<Vec<WebhookDelivery>> {
    let _ = (state, webhook_id, limit);
    Err(pending("list_webhook_deliveries"))
}
