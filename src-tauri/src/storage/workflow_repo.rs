//! Recipes, webhooks, agenda items and markers. Owned by `phase3-storage`.
//!
//! The signatures below are the contract: `recipes`, `webhooks` and `copilot` call them.
//! Every method validates nothing a caller already validated, but every query is
//! parameterized and every write that touches two tables runs in one transaction.

use chrono::{SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension, Row, params};

use crate::contracts::{
    AgendaItem, AgendaOwner, AgendaSource, AppError, AppResult, BUILT_IN_RECIPE_PREFIX,
    DeliveryStatus, DeliveryUpdate, LlmProviderKind, MarkerKind, MeetingMarker, NewDelivery,
    NewRecipeRun, Recipe, RecipeDraft, RecipeFormat, RecipeRun, Webhook, WebhookDelivery,
    WebhookEvent, WebhookFields, WebhookTrigger,
};

use super::Store;
use super::db::storage_err;
use super::memory_repo::normalize_commitment_text;

/// Deliveries kept in the log, newest first. Older ones are dropped as new ones arrive.
pub const MAX_DELIVERIES: u32 = 500;

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn enum_to_str(value: impl serde::Serialize) -> AppResult<String> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => Ok(name),
        _ => Err(AppError::Storage("Enum value could not be stored.".into())),
    }
}

fn invalid_data(col: usize, ty: rusqlite::types::Type, msg: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        col,
        ty,
        Box::new(std::io::Error::new(std::io::ErrorKind::InvalidData, msg)),
    )
}

fn enum_from_sql<T: serde::de::DeserializeOwned>(
    col: usize,
    kind: &str,
    value: &str,
) -> rusqlite::Result<T> {
    serde_json::from_value(serde_json::Value::String(value.to_owned())).map_err(|_| {
        invalid_data(
            col,
            rusqlite::types::Type::Text,
            format!("Unknown {kind}: {value}"),
        )
    })
}

fn json_from_sql<T: serde::de::DeserializeOwned>(
    col: usize,
    kind: &str,
    value: &str,
) -> rusqlite::Result<T> {
    serde_json::from_str(value).map_err(|err| {
        invalid_data(
            col,
            rusqlite::types::Type::Text,
            format!("Unreadable {kind} JSON: {err}"),
        )
    })
}

fn bool_from_sql(col: usize, kind: &str, value: i64) -> rusqlite::Result<bool> {
    match value {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(invalid_data(
            col,
            rusqlite::types::Type::Integer,
            format!("Invalid {kind} flag: {other}"),
        )),
    }
}

fn u32_from_sql(col: usize, kind: &str, value: i64) -> rusqlite::Result<u32> {
    u32::try_from(value).map_err(|_| {
        invalid_data(
            col,
            rusqlite::types::Type::Integer,
            format!("Invalid {kind} value: {value}"),
        )
    })
}

fn u16_from_sql(col: usize, kind: &str, value: i64) -> rusqlite::Result<u16> {
    u16::try_from(value).map_err(|_| {
        invalid_data(
            col,
            rusqlite::types::Type::Integer,
            format!("Invalid {kind} value: {value}"),
        )
    })
}

fn ensure_meeting_exists(conn: &Connection, meeting_id: &str) -> AppResult<()> {
    let found: Option<i64> = conn
        .prepare_cached("SELECT 1 FROM meetings WHERE id = ?1")
        .map_err(storage_err)?
        .query_row(params![meeting_id], |row| row.get(0))
        .optional()
        .map_err(storage_err)?;
    if found.is_none() {
        return Err(AppError::NotFound(format!(
            "Meeting not found: {meeting_id}"
        )));
    }
    Ok(())
}

fn ensure_webhook_exists(conn: &Connection, webhook_id: &str) -> AppResult<()> {
    let found: Option<i64> = conn
        .prepare_cached("SELECT 1 FROM webhooks WHERE id = ?1")
        .map_err(storage_err)?
        .query_row(params![webhook_id], |row| row.get(0))
        .optional()
        .map_err(storage_err)?;
    if found.is_none() {
        return Err(AppError::NotFound(format!(
            "Webhook not found: {webhook_id}"
        )));
    }
    Ok(())
}

fn ensure_recipe_run_exists(conn: &Connection, recipe_run_id: &str) -> AppResult<()> {
    let found: Option<i64> = conn
        .prepare_cached("SELECT 1 FROM recipe_runs WHERE id = ?1")
        .map_err(storage_err)?
        .query_row(params![recipe_run_id], |row| row.get(0))
        .optional()
        .map_err(storage_err)?;
    if found.is_none() {
        return Err(AppError::NotFound(format!(
            "Recipe run not found: {recipe_run_id}"
        )));
    }
    Ok(())
}

fn recipe_from_row(row: &Row<'_>) -> rusqlite::Result<Recipe> {
    let format_str: String = row.get(3)?;
    Ok(Recipe {
        id: row.get(0)?,
        name: row.get(1)?,
        instructions: row.get(2)?,
        output_format: enum_from_sql::<RecipeFormat>(3, "recipe output_format", &format_str)?,
        built_in: false,
    })
}

fn recipe_run_from_row(row: &Row<'_>) -> rusqlite::Result<RecipeRun> {
    let format_str: String = row.get(4)?;
    let provider_str: String = row.get(6)?;
    Ok(RecipeRun {
        id: row.get(0)?,
        meeting_id: row.get(1)?,
        recipe_id: row.get(2)?,
        recipe_name: row.get(3)?,
        output_format: enum_from_sql::<RecipeFormat>(4, "recipe_run output_format", &format_str)?,
        output: row.get(5)?,
        llm_provider: enum_from_sql::<LlmProviderKind>(6, "llm_provider", &provider_str)?,
        llm_model: row.get(7)?,
        created_at: row.get(8)?,
    })
}

fn webhook_from_row(row: &Row<'_>) -> rusqlite::Result<Webhook> {
    let enabled_i64: i64 = row.get(3)?;
    let headers_json: String = row.get(4)?;
    let events_json: String = row.get(5)?;
    Ok(Webhook {
        id: row.get(0)?,
        name: row.get(1)?,
        url: row.get(2)?,
        enabled: bool_from_sql(3, "webhook enabled", enabled_i64)?,
        header_names: json_from_sql::<Vec<String>>(4, "webhook headers", &headers_json)?,
        event_types: json_from_sql::<Vec<WebhookEvent>>(5, "webhook event_types", &events_json)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
    })
}

fn get_webhook_conn(conn: &Connection, id: &str) -> AppResult<Webhook> {
    conn.prepare_cached(
        "SELECT id, name, url, enabled, headers_json, event_types, created_at, updated_at
         FROM webhooks
         WHERE id = ?1",
    )
    .map_err(storage_err)?
    .query_row(params![id], webhook_from_row)
    .optional()
    .map_err(storage_err)?
    .ok_or_else(|| AppError::NotFound(format!("Webhook not found: {id}")))
}

fn delivery_from_row(row: &Row<'_>) -> rusqlite::Result<WebhookDelivery> {
    let event_str: String = row.get(4)?;
    let trigger_str: String = row.get(5)?;
    let status_str: String = row.get(6)?;
    let attempts_i64: i64 = row.get(7)?;
    let response_status_i64: Option<i64> = row.get(8)?;
    let response_status = response_status_i64
        .map(|code| u16_from_sql(8, "delivery response_status", code))
        .transpose()?;
    Ok(WebhookDelivery {
        id: row.get(0)?,
        webhook_id: row.get(1)?,
        meeting_id: row.get(2)?,
        recipe_run_id: row.get(3)?,
        event: enum_from_sql::<WebhookEvent>(4, "delivery event_type", &event_str)?,
        trigger: enum_from_sql::<WebhookTrigger>(5, "delivery trigger_kind", &trigger_str)?,
        status: enum_from_sql::<DeliveryStatus>(6, "delivery status", &status_str)?,
        attempts: u32_from_sql(7, "delivery attempts", attempts_i64)?,
        response_status,
        error: row.get(9)?,
        created_at: row.get(10)?,
        updated_at: row.get(11)?,
    })
}

fn get_delivery_conn(conn: &Connection, id: &str) -> AppResult<WebhookDelivery> {
    conn.prepare_cached(
        "SELECT id, webhook_id, meeting_id, recipe_run_id, event_type, trigger_kind, status,
                attempts, response_status, error, created_at, updated_at
         FROM webhook_deliveries
         WHERE id = ?1",
    )
    .map_err(storage_err)?
    .query_row(params![id], delivery_from_row)
    .optional()
    .map_err(storage_err)?
    .ok_or_else(|| AppError::NotFound(format!("Webhook delivery not found: {id}")))
}

fn owner_from_columns(
    meeting_id: Option<String>,
    event_id: Option<String>,
) -> rusqlite::Result<AgendaOwner> {
    match (meeting_id, event_id) {
        (Some(meeting_id), None) => Ok(AgendaOwner::Meeting { meeting_id }),
        (None, Some(event_id)) => Ok(AgendaOwner::Event { event_id }),
        _ => Err(invalid_data(
            1,
            rusqlite::types::Type::Text,
            "Agenda item has invalid owner columns.".into(),
        )),
    }
}

fn agenda_item_from_row(row: &Row<'_>) -> rusqlite::Result<AgendaItem> {
    let meeting_id: Option<String> = row.get(1)?;
    let event_id: Option<String> = row.get(2)?;
    let pos_i64: i64 = row.get(3)?;
    let checked_i64: i64 = row.get(5)?;
    let source_str: String = row.get(7)?;
    Ok(AgendaItem {
        id: row.get(0)?,
        owner: owner_from_columns(meeting_id, event_id)?,
        position: u32_from_sql(3, "agenda position", pos_i64)?,
        text: row.get(4)?,
        checked: bool_from_sql(5, "agenda checked", checked_i64)?,
        checked_at_ms: row.get(6)?,
        source: enum_from_sql::<AgendaSource>(7, "agenda source", &source_str)?,
    })
}

fn list_agenda_items_conn(conn: &Connection, owner: &AgendaOwner) -> AppResult<Vec<AgendaItem>> {
    match owner {
        AgendaOwner::Meeting { meeting_id } => {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, meeting_id, event_id, position, text, checked, checked_at_ms, source
                     FROM agenda_items
                     WHERE meeting_id = ?1
                     ORDER BY position ASC, rowid ASC",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![meeting_id], agenda_item_from_row)
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
        }
        AgendaOwner::Event { event_id } => {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, meeting_id, event_id, position, text, checked, checked_at_ms, source
                     FROM agenda_items
                     WHERE event_id = ?1
                     ORDER BY position ASC, rowid ASC",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![event_id], agenda_item_from_row)
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
        }
    }
}

fn marker_from_row(row: &Row<'_>) -> rusqlite::Result<MeetingMarker> {
    let kind_str: String = row.get(2)?;
    Ok(MeetingMarker {
        id: row.get(0)?,
        meeting_id: row.get(1)?,
        kind: enum_from_sql::<MarkerKind>(2, "marker kind", &kind_str)?,
        timestamp_ms: row.get(3)?,
        text: row.get(4)?,
        commitment_id: row.get(5)?,
        created_at: row.get(6)?,
    })
}

impl Store {
    // ------------------------------------------------------------ recipes

    /// Custom recipes only, by name. The built-in ones live in `recipes`.
    pub fn list_custom_recipes(&self) -> AppResult<Vec<Recipe>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, name, instructions, output_format
                     FROM recipes
                     ORDER BY name COLLATE NOCASE ASC, name ASC, id ASC",
                )
                .map_err(storage_err)?;
            let rows = stmt.query_map([], recipe_from_row).map_err(storage_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
        })
    }

    /// `NotFound` for an unknown id, built-in ids included.
    pub fn custom_recipe(&self, id: &str) -> AppResult<Recipe> {
        if id.starts_with(BUILT_IN_RECIPE_PREFIX) {
            return Err(AppError::NotFound(format!("Recipe not found: {id}")));
        }
        self.with_conn(|conn| {
            conn.prepare_cached(
                "SELECT id, name, instructions, output_format
                 FROM recipes
                 WHERE id = ?1",
            )
            .map_err(storage_err)?
            .query_row(params![id], recipe_from_row)
            .optional()
            .map_err(storage_err)?
            .ok_or_else(|| AppError::NotFound(format!("Recipe not found: {id}")))
        })
    }

    /// The draft was validated by `recipes`.
    pub fn create_recipe(&self, draft: &RecipeDraft) -> AppResult<Recipe> {
        let output_format = enum_to_str(draft.output_format)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_rfc3339();
        self.with_conn(|conn| {
            conn.prepare_cached(
                "INSERT INTO recipes (id, name, instructions, output_format, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )
            .map_err(storage_err)?
            .execute(params![
                id,
                draft.name,
                draft.instructions,
                output_format,
                now,
                now,
            ])
            .map_err(storage_err)?;
            Ok(Recipe {
                id,
                name: draft.name.clone(),
                instructions: draft.instructions.clone(),
                output_format: draft.output_format,
                built_in: false,
            })
        })
    }

    /// `NotFound` for an unknown id.
    pub fn update_recipe(&self, id: &str, draft: &RecipeDraft) -> AppResult<Recipe> {
        if id.starts_with(BUILT_IN_RECIPE_PREFIX) {
            return Err(AppError::NotFound(format!("Recipe not found: {id}")));
        }
        let output_format = enum_to_str(draft.output_format)?;
        let updated_at = now_rfc3339();
        self.with_conn(|conn| {
            let changed = conn
                .prepare_cached(
                    "UPDATE recipes
                     SET name = ?2, instructions = ?3, output_format = ?4, updated_at = ?5
                     WHERE id = ?1",
                )
                .map_err(storage_err)?
                .execute(params![
                    id,
                    draft.name,
                    draft.instructions,
                    output_format,
                    updated_at,
                ])
                .map_err(storage_err)?;
            if changed == 0 {
                return Err(AppError::NotFound(format!("Recipe not found: {id}")));
            }
            Ok(Recipe {
                id: id.to_owned(),
                name: draft.name.clone(),
                instructions: draft.instructions.clone(),
                output_format: draft.output_format,
                built_in: false,
            })
        })
    }

    /// Saved runs keep their own copy of the name. `NotFound` for an unknown id.
    pub fn delete_recipe(&self, id: &str) -> AppResult<()> {
        if id.starts_with(BUILT_IN_RECIPE_PREFIX) {
            return Err(AppError::NotFound(format!("Recipe not found: {id}")));
        }
        self.with_conn(|conn| {
            let changed = conn
                .prepare_cached("DELETE FROM recipes WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id])
                .map_err(storage_err)?;
            if changed == 0 {
                return Err(AppError::NotFound(format!("Recipe not found: {id}")));
            }
            Ok(())
        })
    }

    /// Never touches the meeting's notes.
    pub fn save_recipe_run(&self, run: &NewRecipeRun) -> AppResult<RecipeRun> {
        let output_format = enum_to_str(run.output_format)?;
        let llm_provider = enum_to_str(run.llm_provider)?;
        let id = uuid::Uuid::new_v4().to_string();
        let created_at = now_rfc3339();
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            ensure_meeting_exists(&tx, &run.meeting_id)?;
            tx.prepare_cached(
                "INSERT INTO recipe_runs
                    (id, meeting_id, recipe_id, recipe_name, output_format, output,
                     llm_provider, llm_model, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .map_err(storage_err)?
            .execute(params![
                id,
                run.meeting_id,
                run.recipe_id,
                run.recipe_name,
                output_format,
                run.output,
                llm_provider,
                run.llm_model,
                created_at,
            ])
            .map_err(storage_err)?;
            tx.commit().map_err(storage_err)?;
            Ok(RecipeRun {
                id,
                meeting_id: run.meeting_id.clone(),
                recipe_id: run.recipe_id.clone(),
                recipe_name: run.recipe_name.clone(),
                output_format: run.output_format,
                output: run.output.clone(),
                llm_provider: run.llm_provider,
                llm_model: run.llm_model.clone(),
                created_at,
            })
        })
    }

    /// Newest first.
    pub fn list_recipe_runs(&self, meeting_id: &str) -> AppResult<Vec<RecipeRun>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, meeting_id, recipe_id, recipe_name, output_format, output,
                            llm_provider, llm_model, created_at
                     FROM recipe_runs
                     WHERE meeting_id = ?1
                     ORDER BY created_at DESC, rowid DESC",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![meeting_id], recipe_run_from_row)
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
        })
    }

    pub fn recipe_run(&self, id: &str) -> AppResult<RecipeRun> {
        self.with_conn(|conn| {
            conn.prepare_cached(
                "SELECT id, meeting_id, recipe_id, recipe_name, output_format, output,
                        llm_provider, llm_model, created_at
                 FROM recipe_runs
                 WHERE id = ?1",
            )
            .map_err(storage_err)?
            .query_row(params![id], recipe_run_from_row)
            .optional()
            .map_err(storage_err)?
            .ok_or_else(|| AppError::NotFound(format!("Recipe run not found: {id}")))
        })
    }

    pub fn delete_recipe_run(&self, id: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            let changed = conn
                .prepare_cached("DELETE FROM recipe_runs WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id])
                .map_err(storage_err)?;
            if changed == 0 {
                return Err(AppError::NotFound(format!("Recipe run not found: {id}")));
            }
            Ok(())
        })
    }

    // ----------------------------------------------------------- webhooks

    /// By name.
    pub fn list_webhooks(&self) -> AppResult<Vec<Webhook>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, name, url, enabled, headers_json, event_types, created_at, updated_at
                     FROM webhooks
                     ORDER BY name COLLATE NOCASE ASC, name ASC, id ASC",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map([], webhook_from_row)
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
        })
    }

    pub fn webhook(&self, id: &str) -> AppResult<Webhook> {
        self.with_conn(|conn| get_webhook_conn(conn, id))
    }

    /// `webhooks` picks the id and saves the secret in the Keychain first; this stores only
    /// the Keychain account name, never the secret.
    pub fn insert_webhook(
        &self,
        id: &str,
        fields: &WebhookFields,
        signing_secret_ref: &str,
    ) -> AppResult<Webhook> {
        let headers_json = serde_json::to_string(&fields.header_names).map_err(storage_err)?;
        let event_types = serde_json::to_string(&fields.event_types).map_err(storage_err)?;
        let now = now_rfc3339();
        self.with_conn(|conn| {
            conn.prepare_cached(
                "INSERT INTO webhooks
                    (id, name, url, enabled, signing_secret_ref, headers_json, event_types,
                     created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            )
            .map_err(storage_err)?
            .execute(params![
                id,
                fields.name,
                fields.url,
                i64::from(fields.enabled),
                signing_secret_ref,
                headers_json,
                event_types,
                now,
                now,
            ])
            .map_err(storage_err)?;
            Ok(Webhook {
                id: id.to_owned(),
                name: fields.name.clone(),
                url: fields.url.clone(),
                enabled: fields.enabled,
                event_types: fields.event_types.clone(),
                header_names: fields.header_names.clone(),
                created_at: now.clone(),
                updated_at: now,
            })
        })
    }

    pub fn update_webhook(&self, id: &str, fields: &WebhookFields) -> AppResult<Webhook> {
        let headers_json = serde_json::to_string(&fields.header_names).map_err(storage_err)?;
        let event_types = serde_json::to_string(&fields.event_types).map_err(storage_err)?;
        let updated_at = now_rfc3339();
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let changed = tx
                .prepare_cached(
                    "UPDATE webhooks
                     SET name = ?2, url = ?3, enabled = ?4, headers_json = ?5,
                         event_types = ?6, updated_at = ?7
                     WHERE id = ?1",
                )
                .map_err(storage_err)?
                .execute(params![
                    id,
                    fields.name,
                    fields.url,
                    i64::from(fields.enabled),
                    headers_json,
                    event_types,
                    updated_at,
                ])
                .map_err(storage_err)?;
            if changed == 0 {
                return Err(AppError::NotFound(format!("Webhook not found: {id}")));
            }
            let updated = get_webhook_conn(&tx, id)?;
            tx.commit().map_err(storage_err)?;
            Ok(updated)
        })
    }

    /// The Keychain account that holds the signing secret.
    pub fn webhook_secret_ref(&self, id: &str) -> AppResult<String> {
        self.with_conn(|conn| {
            conn.prepare_cached("SELECT signing_secret_ref FROM webhooks WHERE id = ?1")
                .map_err(storage_err)?
                .query_row(params![id], |row| row.get(0))
                .optional()
                .map_err(storage_err)?
                .ok_or_else(|| AppError::NotFound(format!("Webhook not found: {id}")))
        })
    }

    /// Deletes its deliveries too. The caller removes its Keychain items.
    pub fn delete_webhook(&self, id: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            let changed = conn
                .prepare_cached("DELETE FROM webhooks WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id])
                .map_err(storage_err)?;
            if changed == 0 {
                return Err(AppError::NotFound(format!("Webhook not found: {id}")));
            }
            Ok(())
        })
    }

    /// Starts with zero attempts. Keeps the newest [`MAX_DELIVERIES`].
    pub fn create_delivery(&self, delivery: &NewDelivery) -> AppResult<WebhookDelivery> {
        let event_type = enum_to_str(delivery.event)?;
        let trigger_kind = enum_to_str(delivery.trigger)?;
        let status = enum_to_str(delivery.status)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = now_rfc3339();
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            ensure_webhook_exists(&tx, &delivery.webhook_id)?;
            if let Some(ref meeting_id) = delivery.meeting_id {
                ensure_meeting_exists(&tx, meeting_id)?;
            }
            if let Some(ref recipe_run_id) = delivery.recipe_run_id {
                ensure_recipe_run_exists(&tx, recipe_run_id)?;
            }
            tx.prepare_cached(
                "INSERT INTO webhook_deliveries
                    (id, webhook_id, meeting_id, recipe_run_id, event_type, trigger_kind, status,
                     attempts, response_status, error, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, NULL, ?8, ?9, ?10)",
            )
            .map_err(storage_err)?
            .execute(params![
                id,
                delivery.webhook_id,
                delivery.meeting_id,
                delivery.recipe_run_id,
                event_type,
                trigger_kind,
                status,
                delivery.error,
                now,
                now,
            ])
            .map_err(storage_err)?;
            tx.prepare_cached(
                "DELETE FROM webhook_deliveries
                 WHERE rowid NOT IN (
                     SELECT rowid FROM webhook_deliveries
                     ORDER BY created_at DESC, rowid DESC
                     LIMIT ?1
                 )",
            )
            .map_err(storage_err)?
            .execute(params![i64::from(MAX_DELIVERIES)])
            .map_err(storage_err)?;
            tx.commit().map_err(storage_err)?;
            Ok(WebhookDelivery {
                id,
                webhook_id: delivery.webhook_id.clone(),
                meeting_id: delivery.meeting_id.clone(),
                recipe_run_id: delivery.recipe_run_id.clone(),
                event: delivery.event,
                trigger: delivery.trigger,
                status: delivery.status,
                attempts: 0,
                response_status: None,
                error: delivery.error.clone(),
                created_at: now.clone(),
                updated_at: now,
            })
        })
    }

    pub fn update_delivery(&self, id: &str, update: &DeliveryUpdate) -> AppResult<WebhookDelivery> {
        let status = enum_to_str(update.status)?;
        let updated_at = now_rfc3339();
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let changed = tx
                .prepare_cached(
                    "UPDATE webhook_deliveries
                     SET status = ?2, attempts = ?3, response_status = ?4, error = ?5,
                         updated_at = ?6
                     WHERE id = ?1",
                )
                .map_err(storage_err)?
                .execute(params![
                    id,
                    status,
                    i64::from(update.attempts),
                    update.response_status.map(i64::from),
                    update.error,
                    updated_at,
                ])
                .map_err(storage_err)?;
            if changed == 0 {
                return Err(AppError::NotFound(format!(
                    "Webhook delivery not found: {id}"
                )));
            }
            let updated = get_delivery_conn(&tx, id)?;
            tx.commit().map_err(storage_err)?;
            Ok(updated)
        })
    }

    pub fn delivery(&self, id: &str) -> AppResult<WebhookDelivery> {
        self.with_conn(|conn| get_delivery_conn(conn, id))
    }

    /// Newest first. Every webhook's when `webhook_id` is `None`. `limit` is capped at
    /// [`MAX_DELIVERIES`].
    pub fn list_deliveries(
        &self,
        webhook_id: Option<&str>,
        limit: u32,
    ) -> AppResult<Vec<WebhookDelivery>> {
        let capped = i64::from(limit.min(MAX_DELIVERIES));
        self.with_conn(|conn| match webhook_id {
            Some(webhook_id) => {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT id, webhook_id, meeting_id, recipe_run_id, event_type,
                                trigger_kind, status, attempts, response_status, error,
                                created_at, updated_at
                         FROM webhook_deliveries
                         WHERE webhook_id = ?1
                         ORDER BY created_at DESC, rowid DESC
                         LIMIT ?2",
                    )
                    .map_err(storage_err)?;
                let rows = stmt
                    .query_map(params![webhook_id, capped], delivery_from_row)
                    .map_err(storage_err)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
            }
            None => {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT id, webhook_id, meeting_id, recipe_run_id, event_type,
                                trigger_kind, status, attempts, response_status, error,
                                created_at, updated_at
                         FROM webhook_deliveries
                         ORDER BY created_at DESC, rowid DESC
                         LIMIT ?1",
                    )
                    .map_err(storage_err)?;
                let rows = stmt
                    .query_map(params![capped], delivery_from_row)
                    .map_err(storage_err)?;
                rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
            }
        })
    }

    // ------------------------------------------------------------- agenda

    /// By position.
    pub fn agenda_items(&self, owner: &AgendaOwner) -> AppResult<Vec<AgendaItem>> {
        self.with_conn(|conn| list_agenda_items_conn(conn, owner))
    }

    /// Appends one item. Returns the owner's whole agenda.
    pub fn add_agenda_item(
        &self,
        owner: &AgendaOwner,
        text: &str,
        source: AgendaSource,
    ) -> AppResult<Vec<AgendaItem>> {
        let source_str = enum_to_str(source)?;
        let id = uuid::Uuid::new_v4().to_string();
        let created_at = now_rfc3339();
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let (meeting_id, event_id, next_pos): (Option<&str>, Option<&str>, i64) = match owner {
                AgendaOwner::Meeting { meeting_id } => {
                    ensure_meeting_exists(&tx, meeting_id)?;
                    let pos: i64 = tx
                        .prepare_cached(
                            "SELECT COALESCE(MAX(position) + 1, 0)
                             FROM agenda_items
                             WHERE meeting_id = ?1",
                        )
                        .map_err(storage_err)?
                        .query_row(params![meeting_id], |row| row.get(0))
                        .map_err(storage_err)?;
                    (Some(meeting_id.as_str()), None, pos)
                }
                AgendaOwner::Event { event_id } => {
                    let pos: i64 = tx
                        .prepare_cached(
                            "SELECT COALESCE(MAX(position) + 1, 0)
                             FROM agenda_items
                             WHERE event_id = ?1",
                        )
                        .map_err(storage_err)?
                        .query_row(params![event_id], |row| row.get(0))
                        .map_err(storage_err)?;
                    (None, Some(event_id.as_str()), pos)
                }
            };
            tx.prepare_cached(
                "INSERT INTO agenda_items
                    (id, meeting_id, event_id, position, text, checked, checked_at_ms, source,
                     created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, ?6, ?7)",
            )
            .map_err(storage_err)?
            .execute(params![
                id, meeting_id, event_id, next_pos, text, source_str, created_at,
            ])
            .map_err(storage_err)?;
            let items = list_agenda_items_conn(&tx, owner)?;
            tx.commit().map_err(storage_err)?;
            Ok(items)
        })
    }

    /// Adds `texts` as calendar items, in order, only when the owner has no items yet;
    /// otherwise changes nothing. Returns the owner's whole agenda.
    pub fn seed_agenda(&self, owner: &AgendaOwner, texts: &[String]) -> AppResult<Vec<AgendaItem>> {
        let source_str = enum_to_str(AgendaSource::Calendar)?;
        let created_at = now_rfc3339();
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let (meeting_id, event_id, existing_count): (Option<&str>, Option<&str>, i64) =
                match owner {
                    AgendaOwner::Meeting { meeting_id } => {
                        ensure_meeting_exists(&tx, meeting_id)?;
                        let count: i64 = tx
                            .prepare_cached(
                                "SELECT COUNT(*) FROM agenda_items WHERE meeting_id = ?1",
                            )
                            .map_err(storage_err)?
                            .query_row(params![meeting_id], |row| row.get(0))
                            .map_err(storage_err)?;
                        (Some(meeting_id.as_str()), None, count)
                    }
                    AgendaOwner::Event { event_id } => {
                        let count: i64 = tx
                            .prepare_cached("SELECT COUNT(*) FROM agenda_items WHERE event_id = ?1")
                            .map_err(storage_err)?
                            .query_row(params![event_id], |row| row.get(0))
                            .map_err(storage_err)?;
                        (None, Some(event_id.as_str()), count)
                    }
                };
            if existing_count == 0 && !texts.is_empty() {
                let mut stmt = tx
                    .prepare_cached(
                        "INSERT INTO agenda_items
                            (id, meeting_id, event_id, position, text, checked, checked_at_ms,
                             source, created_at)
                         VALUES (?1, ?2, ?3, ?4, ?5, 0, NULL, ?6, ?7)",
                    )
                    .map_err(storage_err)?;
                for (position, text) in texts.iter().enumerate() {
                    let id = uuid::Uuid::new_v4().to_string();
                    stmt.execute(params![
                        id,
                        meeting_id,
                        event_id,
                        position as i64,
                        text,
                        source_str,
                        created_at,
                    ])
                    .map_err(storage_err)?;
                }
            }
            let items = list_agenda_items_conn(&tx, owner)?;
            tx.commit().map_err(storage_err)?;
            Ok(items)
        })
    }

    /// Returns the owner's whole agenda.
    pub fn update_agenda_item(&self, id: &str, text: &str) -> AppResult<Vec<AgendaItem>> {
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let owner = tx
                .prepare_cached("SELECT meeting_id, event_id FROM agenda_items WHERE id = ?1")
                .map_err(storage_err)?
                .query_row(params![id], |row| {
                    owner_from_columns(row.get(0)?, row.get(1)?)
                })
                .optional()
                .map_err(storage_err)?
                .ok_or_else(|| AppError::NotFound(format!("Agenda item not found: {id}")))?;
            tx.prepare_cached("UPDATE agenda_items SET text = ?2 WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id, text])
                .map_err(storage_err)?;
            let items = list_agenda_items_conn(&tx, &owner)?;
            tx.commit().map_err(storage_err)?;
            Ok(items)
        })
    }

    /// Unchecking clears `checked_at_ms`. Returns the owner's whole agenda.
    pub fn set_agenda_item_checked(
        &self,
        id: &str,
        checked: bool,
        checked_at_ms: Option<i64>,
    ) -> AppResult<Vec<AgendaItem>> {
        let stored_checked_at = if checked { checked_at_ms } else { None };
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let owner = tx
                .prepare_cached("SELECT meeting_id, event_id FROM agenda_items WHERE id = ?1")
                .map_err(storage_err)?
                .query_row(params![id], |row| {
                    owner_from_columns(row.get(0)?, row.get(1)?)
                })
                .optional()
                .map_err(storage_err)?
                .ok_or_else(|| AppError::NotFound(format!("Agenda item not found: {id}")))?;
            tx.prepare_cached(
                "UPDATE agenda_items SET checked = ?2, checked_at_ms = ?3 WHERE id = ?1",
            )
            .map_err(storage_err)?
            .execute(params![id, i64::from(checked), stored_checked_at])
            .map_err(storage_err)?;
            let items = list_agenda_items_conn(&tx, &owner)?;
            tx.commit().map_err(storage_err)?;
            Ok(items)
        })
    }

    /// Closes the gap in positions. Returns the owner's whole agenda.
    pub fn delete_agenda_item(&self, id: &str) -> AppResult<Vec<AgendaItem>> {
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let (owner, deleted_pos) = tx
                .prepare_cached(
                    "SELECT meeting_id, event_id, position FROM agenda_items WHERE id = ?1",
                )
                .map_err(storage_err)?
                .query_row(params![id], |row| {
                    Ok((
                        owner_from_columns(row.get(0)?, row.get(1)?)?,
                        row.get::<_, i64>(2)?,
                    ))
                })
                .optional()
                .map_err(storage_err)?
                .ok_or_else(|| AppError::NotFound(format!("Agenda item not found: {id}")))?;
            tx.prepare_cached("DELETE FROM agenda_items WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id])
                .map_err(storage_err)?;
            match &owner {
                AgendaOwner::Meeting { meeting_id } => {
                    tx.prepare_cached(
                        "UPDATE agenda_items
                         SET position = position - 1
                         WHERE meeting_id = ?1 AND position > ?2",
                    )
                    .map_err(storage_err)?
                    .execute(params![meeting_id, deleted_pos])
                    .map_err(storage_err)?;
                }
                AgendaOwner::Event { event_id } => {
                    tx.prepare_cached(
                        "UPDATE agenda_items
                         SET position = position - 1
                         WHERE event_id = ?1 AND position > ?2",
                    )
                    .map_err(storage_err)?
                    .execute(params![event_id, deleted_pos])
                    .map_err(storage_err)?;
                }
            }
            let items = list_agenda_items_conn(&tx, &owner)?;
            tx.commit().map_err(storage_err)?;
            Ok(items)
        })
    }

    /// Moves an event's items to the meeting recorded for it, after any the meeting already
    /// has. Returns the meeting's whole agenda.
    pub fn claim_event_agenda(
        &self,
        event_id: &str,
        meeting_id: &str,
    ) -> AppResult<Vec<AgendaItem>> {
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            ensure_meeting_exists(&tx, meeting_id)?;
            let offset: i64 = tx
                .prepare_cached(
                    "SELECT COALESCE(MAX(position) + 1, 0)
                     FROM agenda_items
                     WHERE meeting_id = ?1",
                )
                .map_err(storage_err)?
                .query_row(params![meeting_id], |row| row.get(0))
                .map_err(storage_err)?;
            tx.prepare_cached(
                "UPDATE agenda_items
                 SET meeting_id = ?1, event_id = NULL, position = position + ?2
                 WHERE event_id = ?3",
            )
            .map_err(storage_err)?
            .execute(params![meeting_id, offset, event_id])
            .map_err(storage_err)?;
            let owner = AgendaOwner::Meeting {
                meeting_id: meeting_id.to_owned(),
            };
            let items = list_agenda_items_conn(&tx, &owner)?;
            tx.commit().map_err(storage_err)?;
            Ok(items)
        })
    }

    /// Removes event agendas no meeting claimed, created before `before` (RFC 3339).
    /// Returns how many items were removed.
    pub fn prune_event_agendas(&self, before: &str) -> AppResult<usize> {
        self.with_conn(|conn| {
            conn.prepare_cached(
                "DELETE FROM agenda_items
                 WHERE event_id IS NOT NULL AND meeting_id IS NULL AND created_at < ?1",
            )
            .map_err(storage_err)?
            .execute(params![before])
            .map_err(storage_err)
        })
    }

    // ------------------------------------------------------------ markers

    /// An `Action` marker also creates an open, user-owned commitment with the same text and
    /// time, in the same transaction, and links it.
    pub fn create_marker(
        &self,
        meeting_id: &str,
        kind: MarkerKind,
        timestamp_ms: i64,
        text: &str,
    ) -> AppResult<MeetingMarker> {
        let kind_str = enum_to_str(kind)?;
        let marker_id = uuid::Uuid::new_v4().to_string();
        let created_at = now_rfc3339();
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            ensure_meeting_exists(&tx, meeting_id)?;
            let commitment_id = if kind == MarkerKind::Action {
                let cid = uuid::Uuid::new_v4().to_string();
                tx.prepare_cached(
                    "INSERT INTO commitments
                        (id, meeting_id, owner, text, status, due_hint, timestamp_ms,
                         created_at, user_owned)
                     VALUES (?1, ?2, NULL, ?3, 'open', NULL, ?4, ?5, 1)",
                )
                .map_err(storage_err)?
                .execute(params![cid, meeting_id, text, timestamp_ms, created_at])
                .map_err(storage_err)?;
                Some(cid)
            } else {
                None
            };
            tx.prepare_cached(
                "INSERT INTO meeting_markers
                    (id, meeting_id, kind, timestamp_ms, text, commitment_id, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )
            .map_err(storage_err)?
            .execute(params![
                marker_id,
                meeting_id,
                kind_str,
                timestamp_ms,
                text,
                commitment_id,
                created_at,
            ])
            .map_err(storage_err)?;
            tx.commit().map_err(storage_err)?;
            Ok(MeetingMarker {
                id: marker_id,
                meeting_id: meeting_id.to_owned(),
                kind,
                timestamp_ms,
                text: text.to_owned(),
                commitment_id,
                created_at,
            })
        })
    }

    /// Also rewrites its commitment's text while that commitment exists.
    pub fn update_marker(&self, id: &str, text: &str) -> AppResult<MeetingMarker> {
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let mut marker = tx
                .prepare_cached(
                    "SELECT id, meeting_id, kind, timestamp_ms, text, commitment_id, created_at
                     FROM meeting_markers
                     WHERE id = ?1",
                )
                .map_err(storage_err)?
                .query_row(params![id], marker_from_row)
                .optional()
                .map_err(storage_err)?
                .ok_or_else(|| AppError::NotFound(format!("Marker not found: {id}")))?;
            tx.prepare_cached("UPDATE meeting_markers SET text = ?2 WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id, text])
                .map_err(storage_err)?;
            if let Some(ref cid) = marker.commitment_id {
                let existing: Option<(String, String)> = tx
                    .prepare_cached("SELECT meeting_id, text FROM commitments WHERE id = ?1")
                    .map_err(storage_err)?
                    .query_row(params![cid], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
                    .map_err(storage_err)?;
                if let Some((meeting_id, old_text)) = existing {
                    let old_key = normalize_commitment_text(&old_text);
                    let new_key = normalize_commitment_text(text);
                    if !old_key.is_empty() && old_key != new_key {
                        tx.prepare_cached(
                            "INSERT OR IGNORE INTO commitment_tombstones
                                (meeting_id, text_key, created_at)
                             VALUES (?1, ?2, ?3)",
                        )
                        .map_err(storage_err)?
                        .execute(params![meeting_id, old_key, now_rfc3339()])
                        .map_err(storage_err)?;
                    }
                    tx.prepare_cached(
                        "UPDATE commitments SET text = ?2, user_owned = 1 WHERE id = ?1",
                    )
                    .map_err(storage_err)?
                    .execute(params![cid, text])
                    .map_err(storage_err)?;
                }
            }
            tx.commit().map_err(storage_err)?;
            marker.text = text.to_owned();
            Ok(marker)
        })
    }

    /// Also deletes its commitment, which leaves a tombstone like any deleted commitment.
    pub fn delete_marker(&self, id: &str) -> AppResult<()> {
        self.with_conn(|conn| {
            let tx = conn.transaction().map_err(storage_err)?;
            let commitment_id: Option<String> = tx
                .prepare_cached("SELECT commitment_id FROM meeting_markers WHERE id = ?1")
                .map_err(storage_err)?
                .query_row(params![id], |row| row.get(0))
                .optional()
                .map_err(storage_err)?
                .ok_or_else(|| AppError::NotFound(format!("Marker not found: {id}")))?;
            if let Some(cid) = commitment_id {
                let existing: Option<(String, String)> = tx
                    .prepare_cached("SELECT meeting_id, text FROM commitments WHERE id = ?1")
                    .map_err(storage_err)?
                    .query_row(params![cid], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
                    .map_err(storage_err)?;
                if let Some((meeting_id, text)) = existing {
                    let text_key = normalize_commitment_text(&text);
                    if !text_key.is_empty() {
                        tx.prepare_cached(
                            "INSERT OR IGNORE INTO commitment_tombstones
                                (meeting_id, text_key, created_at)
                             VALUES (?1, ?2, ?3)",
                        )
                        .map_err(storage_err)?
                        .execute(params![meeting_id, text_key, now_rfc3339()])
                        .map_err(storage_err)?;
                    }
                    tx.prepare_cached("DELETE FROM commitments WHERE id = ?1")
                        .map_err(storage_err)?
                        .execute(params![cid])
                        .map_err(storage_err)?;
                }
            }
            tx.prepare_cached("DELETE FROM meeting_markers WHERE id = ?1")
                .map_err(storage_err)?
                .execute(params![id])
                .map_err(storage_err)?;
            tx.commit().map_err(storage_err)?;
            Ok(())
        })
    }

    /// By `timestamp_ms`.
    pub fn list_markers(&self, meeting_id: &str) -> AppResult<Vec<MeetingMarker>> {
        self.with_conn(|conn| {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, meeting_id, kind, timestamp_ms, text, commitment_id, created_at
                     FROM meeting_markers
                     WHERE meeting_id = ?1
                     ORDER BY timestamp_ms ASC, rowid ASC",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![meeting_id], marker_from_row)
                .map_err(storage_err)?;
            rows.collect::<Result<Vec<_>, _>>().map_err(storage_err)
        })
    }
}
