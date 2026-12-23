//! Webhook commands. Owned by `recipes-webhooks`.

use std::{collections::BTreeMap, sync::Arc};

use chrono::{SecondsFormat, Utc};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{
    commands::AppState,
    contracts::{
        ApiKey, AppError, AppResult, CommitmentFilter, CommitmentStatus, DeliveryStatus,
        DeliveryUpdate, NewDelivery, Webhook, WebhookDelivery, WebhookDraft, WebhookEvent,
        WebhookFields, WebhookHeader, WebhookSecret, WebhookTrigger, event,
    },
    privacy::{self, WebhookContent},
    secrets,
    storage::Store,
};

use super::{
    deliver::{self, DeliveryPolicy, DeliveryRequest},
    payload, signing, validate,
};

fn emit_delivery(app: &AppHandle, delivery: &WebhookDelivery) {
    let _ = app.emit(event::WEBHOOK_DELIVERY, delivery);
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn save_headers_secret(webhook_id: &str, headers: &[WebhookHeader]) -> AppResult<()> {
    let account = secrets::webhook_headers_account(webhook_id);
    if headers.is_empty() {
        return secrets::delete_webhook_secret(&account);
    }
    let map: BTreeMap<&str, &str> = headers
        .iter()
        .map(|h| (h.name.as_str(), h.value.as_str()))
        .collect();
    let json = serde_json::to_string(&map)
        .map_err(|_| AppError::Keychain("Could not encode webhook headers.".into()))?;
    secrets::save_webhook_secret(&account, &ApiKey::new(json))
}

fn load_headers_secret(webhook_id: &str) -> AppResult<Vec<WebhookHeader>> {
    let account = secrets::webhook_headers_account(webhook_id);
    let Some(raw) = secrets::load_webhook_secret(&account)? else {
        return Ok(Vec::new());
    };
    let map: BTreeMap<String, String> = serde_json::from_str(raw.expose()).map_err(|_| {
        AppError::Keychain("Saved webhook headers in Keychain could not be read.".into())
    })?;
    Ok(map
        .into_iter()
        .map(|(name, value)| WebhookHeader { name, value })
        .collect())
}

fn load_signing_secret(store: &Store, webhook_id: &str) -> AppResult<ApiKey> {
    let account = store.webhook_secret_ref(webhook_id)?;
    secrets::load_webhook_secret(&account)?.ok_or_else(|| {
        AppError::Keychain(
            "This webhook's signing secret is missing from Keychain. Rotate the secret in Settings."
                .into(),
        )
    })
}

fn record_delivery(app: &AppHandle, store: &Store, new_delivery: NewDelivery) {
    if let Ok(delivery) = store.create_delivery(&new_delivery) {
        emit_delivery(app, &delivery);
    }
}

struct DeliveryJob {
    delivery_id: String,
    url: String,
    event_kind: WebhookEvent,
    body: Vec<u8>,
    signing_secret: ApiKey,
    custom_headers: Vec<WebhookHeader>,
    base_attempts: u32,
}

fn spawn_delivery_task(app: AppHandle, store: Arc<Store>, job: DeliveryJob) {
    tauri::async_runtime::spawn(async move {
        let policy = DeliveryPolicy::default();
        deliver::deliver(
            DeliveryRequest {
                url: &job.url,
                event: job.event_kind,
                body: &job.body,
                signing_secret: job.signing_secret.expose().as_bytes(),
                custom_headers: &job.custom_headers,
                base_attempts: job.base_attempts,
            },
            &policy,
            |update| {
                if let Ok(updated) = store.update_delivery(&job.delivery_id, update) {
                    emit_delivery(&app, &updated);
                }
            },
        )
        .await;
    });
}

/// By name.
#[tauri::command(async)]
pub fn list_webhooks(state: State<'_, AppState>) -> AppResult<Vec<Webhook>> {
    state.store.list_webhooks()
}

/// Generates the signing secret and returns it this once.
#[tauri::command(async)]
pub fn create_webhook(state: State<'_, AppState>, draft: WebhookDraft) -> AppResult<WebhookSecret> {
    let valid = validate::validate_draft(&draft)?;
    let id = uuid::Uuid::new_v4().to_string();
    let signing_secret = signing::generate_signing_secret()?;

    let signing_account = secrets::webhook_signing_account(&id);
    let headers_account = secrets::webhook_headers_account(&id);

    secrets::save_webhook_secret(&signing_account, &ApiKey::new(&signing_secret))?;

    let header_names = match &valid.headers {
        Some(headers) if !headers.is_empty() => {
            if let Err(error) = save_headers_secret(&id, headers) {
                let _ = secrets::delete_webhook_secret(&signing_account);
                return Err(error);
            }
            headers.iter().map(|h| h.name.clone()).collect()
        }
        _ => Vec::new(),
    };

    let fields = WebhookFields {
        name: valid.name,
        url: valid.url,
        enabled: valid.enabled,
        event_types: valid.event_types,
        header_names,
    };

    match state.store.insert_webhook(&id, &fields, &signing_account) {
        Ok(webhook) => Ok(WebhookSecret {
            webhook,
            signing_secret,
        }),
        Err(error) => {
            let _ = secrets::delete_webhook_secret(&signing_account);
            let _ = secrets::delete_webhook_secret(&headers_account);
            Err(error)
        }
    }
}

#[tauri::command(async)]
pub fn update_webhook(
    state: State<'_, AppState>,
    id: String,
    draft: WebhookDraft,
) -> AppResult<Webhook> {
    let existing = state.store.webhook(&id)?;
    let valid = validate::validate_draft(&draft)?;

    let header_names = match &valid.headers {
        None => existing.header_names,
        Some(headers) => {
            save_headers_secret(&id, headers)?;
            headers.iter().map(|h| h.name.clone()).collect()
        }
    };

    let fields = WebhookFields {
        name: valid.name,
        url: valid.url,
        enabled: valid.enabled,
        event_types: valid.event_types,
        header_names,
    };

    state.store.update_webhook(&id, &fields)
}

/// Also removes its Keychain items and its delivery log.
#[tauri::command(async)]
pub fn delete_webhook(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let signing_account = state
        .store
        .webhook_secret_ref(&id)
        .unwrap_or_else(|_| secrets::webhook_signing_account(&id));
    state.store.delete_webhook(&id)?;
    secrets::delete_webhook_secret(&signing_account)?;
    secrets::delete_webhook_secret(&secrets::webhook_headers_account(&id))?;
    Ok(())
}

/// The old secret stops working at once. Returns the new one this once.
#[tauri::command(async)]
pub fn rotate_webhook_secret(state: State<'_, AppState>, id: String) -> AppResult<WebhookSecret> {
    let webhook = state.store.webhook(&id)?;
    let signing_account = state.store.webhook_secret_ref(&id)?;
    let signing_secret = signing::generate_signing_secret()?;
    secrets::save_webhook_secret(&signing_account, &ApiKey::new(&signing_secret))?;
    Ok(WebhookSecret {
        webhook,
        signing_secret,
    })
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
    let webhook = state.store.webhook(&webhook_id)?;
    let detail = state.store.meeting(&meeting_id)?;
    let settings = state.store.settings()?;

    let event_kind = if recipe_run_id.is_some() {
        WebhookEvent::RecipeCompleted
    } else {
        WebhookEvent::MeetingEnhanced
    };

    if let Err(error) = privacy::check_webhook(
        settings.privacy_mode,
        WebhookContent::Meeting {
            local_only: detail.meeting.local_only,
        },
        &webhook.url,
        allow_cloud,
    ) {
        record_delivery(
            &app,
            &state.store,
            NewDelivery {
                webhook_id: webhook.id,
                meeting_id: Some(meeting_id),
                recipe_run_id,
                event: event_kind,
                trigger: WebhookTrigger::Manual,
                status: DeliveryStatus::Blocked,
                error: Some(error.to_string()),
            },
        );
        return Err(error);
    }

    let recipe_run = match &recipe_run_id {
        Some(run_id) => {
            let run = state.store.recipe_run(run_id)?;
            if run.meeting_id != meeting_id {
                return Err(AppError::InvalidInput(
                    "That recipe output does not belong to this meeting.".into(),
                ));
            }
            Some(run)
        }
        None => {
            if detail
                .enhanced_notes
                .as_deref()
                .is_none_or(|notes| notes.trim().is_empty())
            {
                return Err(AppError::InvalidInput(
                    "Enhance this meeting's notes before sending it to a webhook.".into(),
                ));
            }
            None
        }
    };

    let commitments = state.store.list_commitments(&CommitmentFilter {
        meeting_id: Some(meeting_id.clone()),
        status: Some(CommitmentStatus::Open),
    })?;
    let signing_secret = load_signing_secret(&state.store, &webhook.id)?;
    let custom_headers = load_headers_secret(&webhook.id)?;

    let delivery = state.store.create_delivery(&NewDelivery {
        webhook_id: webhook.id.clone(),
        meeting_id: Some(meeting_id),
        recipe_run_id,
        event: event_kind,
        trigger: WebhookTrigger::Manual,
        status: DeliveryStatus::Pending,
        error: None,
    })?;

    let sent_at = now_rfc3339();
    let body = match &recipe_run {
        Some(run) => payload::build_recipe_completed_payload(
            &delivery.id,
            WebhookTrigger::Manual,
            &sent_at,
            &detail,
            run,
            &commitments,
        )?,
        None => payload::build_meeting_enhanced_payload(
            &delivery.id,
            WebhookTrigger::Manual,
            &sent_at,
            &detail,
            &commitments,
        )?,
    };

    emit_delivery(&app, &delivery);
    spawn_delivery_task(
        app,
        Arc::clone(&state.store),
        DeliveryJob {
            delivery_id: delivery.id.clone(),
            url: webhook.url,
            event_kind,
            body,
            signing_secret,
            custom_headers,
            base_attempts: delivery.attempts,
        },
    );

    Ok(delivery)
}

/// A `test` event with no meeting content.
#[tauri::command]
pub async fn send_test_webhook(
    app: AppHandle,
    state: State<'_, AppState>,
    webhook_id: String,
) -> AppResult<WebhookDelivery> {
    let webhook = state.store.webhook(&webhook_id)?;
    let settings = state.store.settings()?;

    privacy::check_webhook(
        settings.privacy_mode,
        WebhookContent::Test,
        &webhook.url,
        false,
    )?;

    let signing_secret = load_signing_secret(&state.store, &webhook.id)?;
    let custom_headers = load_headers_secret(&webhook.id)?;

    let delivery = state.store.create_delivery(&NewDelivery {
        webhook_id: webhook.id.clone(),
        meeting_id: None,
        recipe_run_id: None,
        event: WebhookEvent::Test,
        trigger: WebhookTrigger::Manual,
        status: DeliveryStatus::Pending,
        error: None,
    })?;

    let sent_at = now_rfc3339();
    let body = payload::build_test_payload(&delivery.id, WebhookTrigger::Manual, &sent_at)?;

    emit_delivery(&app, &delivery);
    spawn_delivery_task(
        app,
        Arc::clone(&state.store),
        DeliveryJob {
            delivery_id: delivery.id.clone(),
            url: webhook.url,
            event_kind: WebhookEvent::Test,
            body,
            signing_secret,
            custom_headers,
            base_attempts: delivery.attempts,
        },
    );

    Ok(delivery)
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
    let delivery = state.store.delivery(&delivery_id)?;
    if delivery.status == DeliveryStatus::Pending {
        return Err(AppError::Busy(
            "This delivery is still being sent. Wait for it to finish, then retry.".into(),
        ));
    }
    let webhook = state.store.webhook(&delivery.webhook_id)?;
    let settings = state.store.settings()?;
    let sent_at = now_rfc3339();

    let body = match delivery.event {
        WebhookEvent::Test => {
            privacy::check_webhook(
                settings.privacy_mode,
                WebhookContent::Test,
                &webhook.url,
                false,
            )?;
            payload::build_test_payload(&delivery.id, WebhookTrigger::Manual, &sent_at)?
        }
        WebhookEvent::MeetingEnhanced | WebhookEvent::RecipeCompleted => {
            let meeting_id = delivery.meeting_id.as_deref().ok_or_else(|| {
                AppError::NotFound(
                    "The meeting for this delivery was deleted and cannot be resent.".into(),
                )
            })?;
            let detail = state.store.meeting(meeting_id).map_err(|_| {
                AppError::NotFound(
                    "The meeting for this delivery was deleted and cannot be resent.".into(),
                )
            })?;

            if let Err(error) = privacy::check_webhook(
                settings.privacy_mode,
                WebhookContent::Meeting {
                    local_only: detail.meeting.local_only,
                },
                &webhook.url,
                allow_cloud,
            ) {
                if let Ok(blocked) = state.store.update_delivery(
                    &delivery.id,
                    &DeliveryUpdate {
                        status: DeliveryStatus::Blocked,
                        attempts: delivery.attempts,
                        response_status: None,
                        error: Some(error.to_string()),
                    },
                ) {
                    emit_delivery(&app, &blocked);
                }
                return Err(error);
            }

            let commitments = state.store.list_commitments(&CommitmentFilter {
                meeting_id: Some(meeting_id.to_owned()),
                status: Some(CommitmentStatus::Open),
            })?;

            if delivery.event == WebhookEvent::RecipeCompleted {
                let run_id = delivery.recipe_run_id.as_deref().ok_or_else(|| {
                    AppError::NotFound(
                        "The recipe output for this delivery was deleted and cannot be resent."
                            .into(),
                    )
                })?;
                let run = state.store.recipe_run(run_id).map_err(|_| {
                    AppError::NotFound(
                        "The recipe output for this delivery was deleted and cannot be resent."
                            .into(),
                    )
                })?;
                payload::build_recipe_completed_payload(
                    &delivery.id,
                    WebhookTrigger::Manual,
                    &sent_at,
                    &detail,
                    &run,
                    &commitments,
                )?
            } else {
                payload::build_meeting_enhanced_payload(
                    &delivery.id,
                    WebhookTrigger::Manual,
                    &sent_at,
                    &detail,
                    &commitments,
                )?
            }
        }
    };

    let signing_secret = load_signing_secret(&state.store, &webhook.id)?;
    let custom_headers = load_headers_secret(&webhook.id)?;

    let pending = state.store.update_delivery(
        &delivery.id,
        &DeliveryUpdate {
            status: DeliveryStatus::Pending,
            attempts: delivery.attempts,
            response_status: None,
            error: None,
        },
    )?;

    emit_delivery(&app, &pending);
    spawn_delivery_task(
        app,
        Arc::clone(&state.store),
        DeliveryJob {
            delivery_id: pending.id.clone(),
            url: webhook.url,
            event_kind: pending.event,
            body,
            signing_secret,
            custom_headers,
            base_attempts: pending.attempts,
        },
    );

    Ok(pending)
}

/// Newest first; every webhook's when `webhook_id` is null.
#[tauri::command(async)]
pub fn list_webhook_deliveries(
    state: State<'_, AppState>,
    webhook_id: Option<String>,
    limit: u32,
) -> AppResult<Vec<WebhookDelivery>> {
    state.store.list_deliveries(webhook_id.as_deref(), limit)
}

/// Dispatches an automatic delivery to every enabled webhook subscribed to `event_kind`,
/// each in its own task. Never fails the caller.
pub(crate) fn dispatch_automatic(
    app: &AppHandle,
    event_kind: WebhookEvent,
    meeting_id: &str,
    recipe_run_id: Option<&str>,
) {
    if event_kind == WebhookEvent::Test {
        return;
    }

    let app = app.clone();
    let meeting_id = meeting_id.to_owned();
    let recipe_run_id = recipe_run_id.map(ToOwned::to_owned);

    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let Ok(webhooks) = state.store.list_webhooks() else {
            return;
        };

        let targets: Vec<Webhook> = webhooks
            .into_iter()
            .filter(|w| w.enabled && w.event_types.contains(&event_kind))
            .collect();
        if targets.is_empty() {
            return;
        }

        let Ok(settings) = state.store.settings() else {
            return;
        };
        let Ok(detail) = state.store.meeting(&meeting_id) else {
            return;
        };
        let recipe_run = match (&event_kind, &recipe_run_id) {
            (WebhookEvent::RecipeCompleted, Some(run_id)) => {
                let Ok(run) = state.store.recipe_run(run_id) else {
                    return;
                };
                Some(run)
            }
            (WebhookEvent::RecipeCompleted, None) => return,
            _ => None,
        };
        let commitments = state
            .store
            .list_commitments(&CommitmentFilter {
                meeting_id: Some(meeting_id.clone()),
                status: Some(CommitmentStatus::Open),
            })
            .unwrap_or_default();

        let detail = Arc::new(detail);
        let recipe_run = Arc::new(recipe_run);
        let commitments = Arc::new(commitments);

        for webhook in targets {
            let app = app.clone();
            let store = Arc::clone(&state.store);
            let detail = Arc::clone(&detail);
            let recipe_run = Arc::clone(&recipe_run);
            let commitments = Arc::clone(&commitments);
            let meeting_id = meeting_id.clone();
            let recipe_run_id = recipe_run_id.clone();

            tauri::async_runtime::spawn(async move {
                // Automatic sends never override Local-Only privacy rules.
                if let Err(error) = privacy::check_webhook(
                    settings.privacy_mode,
                    WebhookContent::Meeting {
                        local_only: detail.meeting.local_only,
                    },
                    &webhook.url,
                    false,
                ) {
                    record_delivery(
                        &app,
                        &store,
                        NewDelivery {
                            webhook_id: webhook.id,
                            meeting_id: Some(meeting_id),
                            recipe_run_id,
                            event: event_kind,
                            trigger: WebhookTrigger::Automatic,
                            status: DeliveryStatus::Blocked,
                            error: Some(error.to_string()),
                        },
                    );
                    return;
                }

                let signing_secret = match load_signing_secret(&store, &webhook.id) {
                    Ok(secret) => secret,
                    Err(error) => {
                        if let Ok(failed) = store.create_delivery(&NewDelivery {
                            webhook_id: webhook.id.clone(),
                            meeting_id: Some(meeting_id),
                            recipe_run_id,
                            event: event_kind,
                            trigger: WebhookTrigger::Automatic,
                            status: DeliveryStatus::Failed,
                            error: Some(error.to_string()),
                        }) {
                            emit_delivery(&app, &failed);
                        }
                        return;
                    }
                };
                let custom_headers = match load_headers_secret(&webhook.id) {
                    Ok(headers) => headers,
                    Err(error) => {
                        if let Ok(failed) = store.create_delivery(&NewDelivery {
                            webhook_id: webhook.id.clone(),
                            meeting_id: Some(meeting_id),
                            recipe_run_id,
                            event: event_kind,
                            trigger: WebhookTrigger::Automatic,
                            status: DeliveryStatus::Failed,
                            error: Some(error.to_string()),
                        }) {
                            emit_delivery(&app, &failed);
                        }
                        return;
                    }
                };

                let Ok(delivery) = store.create_delivery(&NewDelivery {
                    webhook_id: webhook.id.clone(),
                    meeting_id: Some(meeting_id),
                    recipe_run_id,
                    event: event_kind,
                    trigger: WebhookTrigger::Automatic,
                    status: DeliveryStatus::Pending,
                    error: None,
                }) else {
                    return;
                };

                let sent_at = now_rfc3339();
                let body = match recipe_run.as_ref() {
                    Some(run) => payload::build_recipe_completed_payload(
                        &delivery.id,
                        WebhookTrigger::Automatic,
                        &sent_at,
                        &detail,
                        run,
                        &commitments,
                    ),
                    None => payload::build_meeting_enhanced_payload(
                        &delivery.id,
                        WebhookTrigger::Automatic,
                        &sent_at,
                        &detail,
                        &commitments,
                    ),
                };

                let body = match body {
                    Ok(body) => body,
                    Err(error) => {
                        if let Ok(failed) = store.update_delivery(
                            &delivery.id,
                            &DeliveryUpdate {
                                status: DeliveryStatus::Failed,
                                attempts: 0,
                                response_status: None,
                                error: Some(error.to_string()),
                            },
                        ) {
                            emit_delivery(&app, &failed);
                        }
                        return;
                    }
                };

                emit_delivery(&app, &delivery);
                let policy = DeliveryPolicy::default();
                deliver::deliver(
                    DeliveryRequest {
                        url: &webhook.url,
                        event: event_kind,
                        body: &body,
                        signing_secret: signing_secret.expose().as_bytes(),
                        custom_headers: &custom_headers,
                        base_attempts: delivery.attempts,
                    },
                    &policy,
                    |update| {
                        if let Ok(updated) = store.update_delivery(&delivery.id, update) {
                            emit_delivery(&app, &updated);
                        }
                    },
                )
                .await;
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use crate::{
        contracts::{
            DeliveryStatus, DeliveryUpdate, NewDelivery, WebhookEvent, WebhookFields,
            WebhookTrigger,
        },
        secrets,
        storage::Store,
    };

    fn test_store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let audio = dir.path().join("audio");
        std::fs::create_dir_all(&audio).unwrap();
        let store = Store::open(&dir.path().join("test.sqlite3"), &audio).unwrap();
        (dir, store)
    }

    #[test]
    fn webhook_crud_and_delivery_log_lifecycle() {
        let (_dir, store) = test_store();

        let id = uuid::Uuid::new_v4().to_string();
        let secret_ref = secrets::webhook_signing_account(&id);
        let fields = WebhookFields {
            name: "Local Collector".into(),
            url: "http://127.0.0.1:5678/hook".into(),
            enabled: true,
            event_types: vec![WebhookEvent::MeetingEnhanced],
            header_names: vec!["Authorization".into()],
        };

        let created = store.insert_webhook(&id, &fields, &secret_ref).unwrap();
        assert_eq!(created.id, id);
        assert_eq!(created.header_names, vec!["Authorization"]);
        assert_eq!(store.webhook_secret_ref(&id).unwrap(), secret_ref);
        assert_eq!(store.list_webhooks().unwrap().len(), 1);

        let updated = store
            .update_webhook(
                &id,
                &WebhookFields {
                    enabled: false,
                    ..fields
                },
            )
            .unwrap();
        assert!(!updated.enabled);

        let delivery = store
            .create_delivery(&NewDelivery {
                webhook_id: id.clone(),
                meeting_id: None,
                recipe_run_id: None,
                event: WebhookEvent::Test,
                trigger: WebhookTrigger::Manual,
                status: DeliveryStatus::Pending,
                error: None,
            })
            .unwrap();
        assert_eq!(delivery.attempts, 0);
        assert_eq!(delivery.status, DeliveryStatus::Pending);

        let done = store
            .update_delivery(
                &delivery.id,
                &DeliveryUpdate {
                    status: DeliveryStatus::Delivered,
                    attempts: 1,
                    response_status: Some(200),
                    error: None,
                },
            )
            .unwrap();
        assert_eq!(done.status, DeliveryStatus::Delivered);
        assert_eq!(done.attempts, 1);
        assert_eq!(done.response_status, Some(200));

        let listed = store.list_deliveries(Some(&id), 20).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, delivery.id);

        store.delete_webhook(&id).unwrap();
        assert!(store.list_webhooks().unwrap().is_empty());
        assert!(store.list_deliveries(Some(&id), 20).unwrap().is_empty());
    }
}
