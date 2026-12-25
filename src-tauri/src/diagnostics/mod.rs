//! Health report and redacted diagnostics export.
//!
//! Everything here is read-only: no permission prompts, no database writes, no vault writes,
//! no Keychain writes and no network requests. The health report exposes allowlisted status
//! flags with home paths replaced by `~` and account/host names removed, and the diagnostics
//! export adds only integer counts of stored items beside that report.

pub mod redact;

#[cfg(test)]
mod tests;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use chrono::{SecondsFormat, Utc};
use tauri::{AppHandle, State};
use tauri_plugin_dialog::DialogExt;

use crate::{
    commands::AppState,
    contracts::{
        AppError, AppResult, AudioDeviceHealth, HealthPermissions, HealthReport, InboxHealth,
        InboxStatus, McpHealth, ModelId, ModelState, SecretsStatus, Settings, VaultHealth,
        VaultState,
    },
    export::commands::write_export,
    storage::Store,
    stt::models::ModelStore,
    watcher::VaultWatch,
};

pub use redact::{
    RedactionContext, UserIdentity, collect_home_variants, redact_device_name, redact_home_path,
    scrub_home_text,
};

/// Version of the allowlisted diagnostics bundle format.
pub const REDACTED_DIAGNOSTICS_SCHEMA_VERSION: u32 = 1;

/// What the redacted export includes and, explicitly, what it never includes.
pub const REDACTION_POLICY: &str = "Allowlisted health flags and item counts only. Transcripts, notes, titles, speaker names, glossary terms, webhook URLs, API keys and raw home paths are excluded.";

/// Integer counts of stored items only: never titles, names, paths or note text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RedactedCounts {
    pub meetings: u32,
    pub spaces: u32,
    pub webhooks: u32,
    pub glossary_terms: u32,
    pub open_commitments: u32,
}

/// Strictly allowlisted diagnostics export. Every field is either a status flag, a redacted
/// path, an enum name or an integer count.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RedactedDiagnosticsBundle {
    pub schema_version: u32,
    pub redaction_policy: &'static str,
    pub health: HealthReport,
    pub counts: RedactedCounts,
}

/// Reads the live health snapshot and returns it. Blocking checks run off the async executor.
#[tauri::command]
pub async fn get_health_report(
    app: AppHandle,
    state: State<'_, AppState>,
    watch: State<'_, VaultWatch>,
) -> AppResult<HealthReport> {
    collect_health_report(&app, &state, &watch).await
}

/// Saves the redacted diagnostics JSON where the user picks in the Save panel. `None` when the
/// panel was cancelled; otherwise the file name written.
#[tauri::command]
pub async fn export_redacted_diagnostics(
    app: AppHandle,
    state: State<'_, AppState>,
    watch: State<'_, VaultWatch>,
) -> AppResult<Option<String>> {
    let health = collect_health_report(&app, &state, &watch).await?;
    let store = Arc::clone(&state.store);
    let (counts, context) = crate::commands::blocking(move || {
        let counts = redacted_counts(&store)?;
        let context = RedactionContext::collect();
        Ok((counts, context))
    })
    .await?;
    let payload = build_redacted_diagnostics_json_with_context(health, counts, &context)?;
    let suggested_name = format!(
        "ai-notetaker-diagnostics-{}.json",
        chrono::Local::now().format("%Y%m%d")
    );

    crate::commands::blocking(move || {
        let picked = app
            .dialog()
            .file()
            .set_file_name(&suggested_name)
            .add_filter("JSON", &["json"])
            .blocking_save_file();
        let picked_path = picked
            .map(|file_path| {
                file_path.into_path().map_err(|err| {
                    AppError::Storage(format!("Could not use the chosen path: {err}"))
                })
            })
            .transpose()?;
        save_diagnostics_to_picked(picked_path, &payload, &suggested_name)
    })
    .await
}

/// Writes the report to the path the Save panel returned, or does nothing when the panel was
/// cancelled. Split from the dialog so the cancelled path can be tested without a window.
fn save_diagnostics_to_picked(
    picked: Option<PathBuf>,
    payload: &str,
    suggested_name: &str,
) -> AppResult<Option<String>> {
    let Some(dest) = picked else {
        return Ok(None);
    };
    write_diagnostics_file(&dest, payload)?;
    let written_name = dest
        .file_name()
        .and_then(|name| name.to_str())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| suggested_name.to_owned());
    Ok(Some(written_name))
}

/// Collects the live health report. Blocking SQLite, CoreAudio, Speech and identity checks all
/// run inside [`crate::commands::blocking`].
pub(crate) async fn collect_health_report(
    app: &AppHandle,
    state: &AppState,
    watch: &VaultWatch,
) -> AppResult<HealthReport> {
    let app = app.clone();
    let store = Arc::clone(&state.store);
    let models = Arc::clone(&state.models);
    let watcher_state = watch.status().state;

    crate::commands::blocking(move || {
        let settings = store.settings()?;
        let context = RedactionContext::collect();
        let home_variants = &context.home_variants;
        let (db_schema_version, sqlite_integrity_ok, sqlite_integrity_summary) =
            db_health(&store, home_variants)?;
        let permission_report = crate::audio::permissions();
        let permissions = HealthPermissions {
            microphone: permission_report.microphone,
            system_audio: permission_report.system_audio,
            calendars: crate::calendar::permission(),
        };
        let (default_input, default_output) = crate::audio::default_device_names();
        let inbox_status = crate::inbox::current_status(&app);
        let exe_path = std::env::current_exe()
            .ok()
            .map(|path| std::fs::canonicalize(&path).unwrap_or(path));
        let apple_speech = crate::stt::apple_speech::status(settings.stt_language.as_deref());
        let installed_models = installed_model_ids(&models);
        let secrets_configured = secrets_configured();

        let mut report = HealthReport {
            app_version: env!("CARGO_PKG_VERSION").to_owned(),
            macos_version: macos_version(),
            db_schema_version,
            sqlite_integrity_ok,
            sqlite_integrity_summary,
            permissions,
            audio_devices: AudioDeviceHealth {
                default_input,
                default_output,
            },
            vault: vault_health(&settings, watcher_state, home_variants),
            inbox: inbox_health(&settings, &inbox_status, home_variants),
            mcp: evaluate_mcp_health(
                exe_path.as_deref(),
                settings.mcp_allow_local_only,
                home_variants,
            ),
            privacy_mode: settings.privacy_mode,
            local_stt_engine: settings.local_stt_engine,
            apple_speech,
            installed_models,
            secrets_configured,
            generated_at: now_rfc3339(),
            voice_typing: crate::dictation::health(&settings),
        };
        scrub_health_report(&mut report, &context);
        Ok(report)
    })
    .await
}

/// Builds the strict allowlist export using the current machine's redaction context and
/// serializes it as pretty JSON with a trailing newline.
pub fn build_redacted_diagnostics_json(
    health: HealthReport,
    counts: RedactedCounts,
) -> AppResult<String> {
    build_redacted_diagnostics_json_with_context(health, counts, &RedactionContext::collect())
}

/// As [`build_redacted_diagnostics_json`], with an explicit redaction context. Every string
/// value is scrubbed before serialization, so nothing is filtered by editing JSON text.
pub fn build_redacted_diagnostics_json_with_context(
    mut health: HealthReport,
    counts: RedactedCounts,
    context: &RedactionContext,
) -> AppResult<String> {
    scrub_health_report(&mut health, context);
    let bundle = RedactedDiagnosticsBundle {
        schema_version: REDACTED_DIAGNOSTICS_SCHEMA_VERSION,
        redaction_policy: REDACTION_POLICY,
        health,
        counts,
    };
    let mut json = serde_json::to_string_pretty(&bundle).map_err(|err| {
        AppError::Storage(format!("Could not encode the diagnostics report: {err}"))
    })?;
    json.push('\n');
    Ok(json)
}

/// Scrub every string field of a health report with the caller's redaction context.
fn scrub_health_report(health: &mut HealthReport, context: &RedactionContext) {
    health.app_version = context.scrub_text(&health.app_version);
    health.macos_version = context.scrub_text(&health.macos_version);
    health.sqlite_integrity_summary = context.scrub_text(&health.sqlite_integrity_summary);
    health.audio_devices.default_input = health
        .audio_devices
        .default_input
        .take()
        .map(|name| context.redact_device_name(&name));
    health.audio_devices.default_output = health
        .audio_devices
        .default_output
        .take()
        .map(|name| context.redact_device_name(&name));
    health.vault.redacted_path = health
        .vault
        .redacted_path
        .take()
        .map(|path| context.redact_path(&path));
    health.inbox.redacted_path = health
        .inbox
        .redacted_path
        .take()
        .map(|path| context.redact_path(&path));
    health.mcp.warning = health
        .mcp
        .warning
        .take()
        .map(|warning| context.scrub_text(&warning));
    health.mcp.redacted_binary_path = health
        .mcp
        .redacted_binary_path
        .take()
        .map(|path| context.redact_path(&path));
    health.apple_speech.message = context.scrub_text(&health.apple_speech.message);
}

/// Pure MCP install-location check. App Translocation runs the app from a temporary path that
/// breaks MCP clients configured with it.
pub fn evaluate_mcp_health(
    exe_path: Option<&Path>,
    allow_local_only: bool,
    home_variants: &[String],
) -> McpHealth {
    let raw_path = exe_path.map(|path| path.to_string_lossy().into_owned());
    let translocated = raw_path
        .as_deref()
        .is_some_and(|path| path.contains("/AppTranslocation/"));
    let install_location_ok = !translocated
        && raw_path
            .as_deref()
            .is_some_and(|path| path.starts_with("/Applications/"));
    let warning = if translocated {
        Some(
            "Move AI Notetaker to /Applications first; macOS App Translocation uses a temporary path that breaks MCP clients."
                .to_owned(),
        )
    } else if !install_location_ok {
        Some("Install AI Notetaker in /Applications for a stable --mcp-stdio path.".to_owned())
    } else {
        None
    };
    McpHealth {
        install_location_ok,
        translocated,
        warning: warning
            .map(|warning| redact::scrub_home_text_with_variants(&warning, home_variants)),
        redacted_binary_path: raw_path.map(|path| redact::redact_home_path(&path, home_variants)),
        allow_local_only,
    }
}

fn vault_health(
    settings: &Settings,
    watcher_state: VaultState,
    home_variants: &[String],
) -> VaultHealth {
    let configured_path = settings.vault_path.as_deref();
    VaultHealth {
        configured: configured_path.is_some(),
        accessible: configured_path.is_some_and(|path| Path::new(path).is_dir()),
        watcher_state,
        redacted_path: configured_path.map(|path| redact::redact_home_path(path, home_variants)),
    }
}

fn inbox_health(
    settings: &Settings,
    status: &InboxStatus,
    home_variants: &[String],
) -> InboxHealth {
    InboxHealth {
        enabled: settings.inbox_enabled,
        state: status.state,
        waiting: status.waiting,
        existing: status.existing,
        redacted_path: settings
            .inbox_path
            .as_deref()
            .map(|path| redact::redact_home_path(path, home_variants)),
    }
}

fn integrity_from_result(result: AppResult<String>, home_variants: &[String]) -> (bool, String) {
    match result {
        Ok(summary) if summary == "ok" => (true, "ok".to_owned()),
        Ok(summary) => (false, redact::redact_home_path(&summary, home_variants)),
        Err(error) => (
            false,
            redact::redact_home_path(&format!("unknown: {error}"), home_variants),
        ),
    }
}

fn db_health(store: &Store, home_variants: &[String]) -> AppResult<(i64, bool, String)> {
    let db_schema_version = store.with_conn(|conn| {
        conn.pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(storage_error)
    })?;
    let integrity = store.with_conn(|conn| {
        conn.query_row("PRAGMA quick_check(1)", [], |row| row.get::<_, String>(0))
            .map_err(storage_error)
    });
    let (sqlite_integrity_ok, sqlite_integrity_summary) =
        integrity_from_result(integrity, home_variants);
    Ok((
        db_schema_version,
        sqlite_integrity_ok,
        sqlite_integrity_summary,
    ))
}

fn redacted_counts(store: &Store) -> AppResult<RedactedCounts> {
    store.with_conn(|conn| {
        let count = |sql: &str| -> AppResult<u32> {
            let count: i64 = conn
                .query_row(sql, [], |row| row.get(0))
                .map_err(storage_error)?;
            Ok(u32::try_from(count).unwrap_or(u32::MAX))
        };
        Ok(RedactedCounts {
            meetings: count("SELECT COUNT(*) FROM meetings")?,
            spaces: count("SELECT COUNT(*) FROM spaces")?,
            webhooks: count("SELECT COUNT(*) FROM webhooks")?,
            glossary_terms: count("SELECT COUNT(*) FROM glossary_terms")?,
            open_commitments: count("SELECT COUNT(*) FROM commitments WHERE status = 'open'")?,
        })
    })
}

fn write_diagnostics_file(dest: &Path, payload: &str) -> AppResult<()> {
    write_export(dest, payload.as_bytes())
}

fn installed_model_ids(models: &ModelStore) -> Vec<ModelId> {
    models
        .list()
        .map(|models| {
            models
                .into_iter()
                .filter(|model| matches!(&model.status, ModelState::Installed))
                .map(|model| model.id)
                .collect()
        })
        .unwrap_or_default()
}

fn secrets_configured() -> SecretsStatus {
    crate::secrets::status().unwrap_or(SecretsStatus {
        deepgram: false,
        anthropic: false,
        openai_compatible: false,
        embeddings: false,
    })
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn storage_error(error: impl std::fmt::Display) -> AppError {
    AppError::Storage(error.to_string())
}

fn macos_version() -> String {
    redact::sysctl_string(c"kern.osproductversion").unwrap_or_else(|| "unknown".to_owned())
}
