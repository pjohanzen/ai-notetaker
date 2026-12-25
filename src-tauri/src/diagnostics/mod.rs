//! Health report and redacted diagnostics export. Stubbed until a later Phase 5 cycle.

use tauri::{AppHandle, State};

use crate::{
    commands::AppState,
    contracts::{AppError, AppResult, HealthReport},
    watcher::VaultWatch,
};

#[tauri::command]
pub async fn get_health_report(
    _app: AppHandle,
    _state: State<'_, AppState>,
    _watch: State<'_, VaultWatch>,
) -> AppResult<HealthReport> {
    Err(AppError::NotImplemented(
        "The health report is not implemented yet.".to_owned(),
    ))
}

#[tauri::command]
pub async fn export_redacted_diagnostics(
    _app: AppHandle,
    _state: State<'_, AppState>,
    _watch: State<'_, VaultWatch>,
) -> AppResult<Option<String>> {
    Err(AppError::NotImplemented(
        "Exporting diagnostics is not implemented yet.".to_owned(),
    ))
}
