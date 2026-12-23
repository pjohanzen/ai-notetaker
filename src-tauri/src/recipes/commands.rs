//! Recipe commands. Owned by `recipes-webhooks`.

use tauri::{AppHandle, State};

use crate::{
    commands::AppState,
    contracts::{AppError, AppResult, Recipe, RecipeDraft, RecipeRun},
};

fn pending(what: &str) -> AppError {
    AppError::NotImplemented(format!("{what} (recipes-webhooks)"))
}

/// Built-in recipes first, then custom ones by name.
#[tauri::command(async)]
pub fn list_recipes(state: State<'_, AppState>) -> AppResult<Vec<Recipe>> {
    let _ = state;
    Err(pending("list_recipes"))
}

#[tauri::command(async)]
pub fn create_recipe(state: State<'_, AppState>, draft: RecipeDraft) -> AppResult<Recipe> {
    let _ = (state, draft);
    Err(pending("create_recipe"))
}

/// `InvalidInput` for a built-in recipe.
#[tauri::command(async)]
pub fn update_recipe(
    state: State<'_, AppState>,
    id: String,
    draft: RecipeDraft,
) -> AppResult<Recipe> {
    let _ = (state, id, draft);
    Err(pending("update_recipe"))
}

/// `InvalidInput` for a built-in recipe. Saved outputs stay.
#[tauri::command(async)]
pub fn delete_recipe(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let _ = (state, id);
    Err(pending("delete_recipe"))
}

/// Rejects with `CloudBlocked` in Local-Only mode unless the model is local, like
/// `enhance_notes`; `allow_cloud` repeats it once. `Busy` while the meeting records.
#[tauri::command]
pub async fn run_recipe(
    app: AppHandle,
    state: State<'_, AppState>,
    meeting_id: String,
    recipe_id: String,
    allow_cloud: bool,
) -> AppResult<RecipeRun> {
    let _ = (app, state, meeting_id, recipe_id, allow_cloud);
    Err(pending("run_recipe"))
}

/// Newest first.
#[tauri::command(async)]
pub fn list_recipe_runs(
    state: State<'_, AppState>,
    meeting_id: String,
) -> AppResult<Vec<RecipeRun>> {
    let _ = (state, meeting_id);
    Err(pending("list_recipe_runs"))
}

#[tauri::command(async)]
pub fn delete_recipe_run(state: State<'_, AppState>, id: String) -> AppResult<()> {
    let _ = (state, id);
    Err(pending("delete_recipe_run"))
}
