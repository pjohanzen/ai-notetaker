//! Recipe commands. Owned by `recipes-webhooks`.

use tauri::{AppHandle, State};

use crate::{
    commands::AppState,
    contracts::{AppError, AppResult, NewRecipeRun, Recipe, RecipeDraft, RecipeRun, WebhookEvent},
    insights, webhooks,
};

use super::{
    MAX_RECIPE_TOKENS, build_prompt, built_in_recipes, find_built_in, is_built_in_id,
    validate_draft, validate_output,
};

/// Built-in recipes first, then custom ones by name.
#[tauri::command(async)]
pub fn list_recipes(state: State<'_, AppState>) -> AppResult<Vec<Recipe>> {
    let mut recipes = built_in_recipes();
    recipes.extend(state.store.list_custom_recipes()?);
    Ok(recipes)
}

#[tauri::command(async)]
pub fn create_recipe(state: State<'_, AppState>, draft: RecipeDraft) -> AppResult<Recipe> {
    let clean = validate_draft(&draft)?;
    state.store.create_recipe(&clean)
}

/// `InvalidInput` for a built-in recipe.
#[tauri::command(async)]
pub fn update_recipe(
    state: State<'_, AppState>,
    id: String,
    draft: RecipeDraft,
) -> AppResult<Recipe> {
    if is_built_in_id(&id) {
        return Err(AppError::InvalidInput(
            "Built-in recipes cannot be edited.".into(),
        ));
    }
    let clean = validate_draft(&draft)?;
    state.store.update_recipe(&id, &clean)
}

/// `InvalidInput` for a built-in recipe. Saved outputs stay.
#[tauri::command(async)]
pub fn delete_recipe(state: State<'_, AppState>, id: String) -> AppResult<()> {
    if is_built_in_id(&id) {
        return Err(AppError::InvalidInput(
            "Built-in recipes cannot be deleted.".into(),
        ));
    }
    state.store.delete_recipe(&id)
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
    state.ensure_not_recording(&meeting_id).await?;

    let recipe = if is_built_in_id(&recipe_id) {
        find_built_in(&recipe_id).ok_or_else(|| {
            AppError::NotFound(format!("Built-in recipe \"{recipe_id}\" was not found."))
        })?
    } else {
        state.store.custom_recipe(&recipe_id)?
    };

    let settings = state.store.settings_for(&[&meeting_id])?;
    let detail = insights::with_speaker_names(state.store.meeting(&meeting_id)?);
    let prompt = build_prompt(&recipe, &detail)?;
    let response = insights::complete(&settings, prompt, MAX_RECIPE_TOKENS, allow_cloud).await?;
    let output = validate_output(&response, recipe.output_format, &detail)?;

    let run = state.store.save_recipe_run(&NewRecipeRun {
        meeting_id: meeting_id.clone(),
        recipe_id: recipe.id,
        recipe_name: recipe.name,
        output_format: recipe.output_format,
        output,
        llm_provider: settings.llm_provider,
        llm_model: settings.llm_model,
    })?;

    webhooks::dispatch_automatic(
        &app,
        WebhookEvent::RecipeCompleted,
        &meeting_id,
        Some(&run.id),
    );

    Ok(run)
}

/// Newest first.
#[tauri::command(async)]
pub fn list_recipe_runs(
    state: State<'_, AppState>,
    meeting_id: String,
) -> AppResult<Vec<RecipeRun>> {
    state.store.list_recipe_runs(&meeting_id)
}

#[tauri::command(async)]
pub fn delete_recipe_run(state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.store.delete_recipe_run(&id)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use crate::{
        contracts::{LlmProviderKind, MeetingStatus, NewRecipeRun, RecipeDraft, RecipeFormat},
        recipes::{
            BUILT_IN_EXECUTIVE_SUMMARY_ID, built_in_recipes, is_built_in_id, validate_draft,
        },
        storage::Store,
    };

    fn test_store() -> (TempDir, Store) {
        let dir = TempDir::new().unwrap();
        let vault = dir.path().join("vault");
        let audio = dir.path().join("audio");
        std::fs::create_dir_all(&vault).unwrap();
        std::fs::create_dir_all(&audio).unwrap();
        let store = Store::open(&dir.path().join("test.sqlite3"), &audio).unwrap();
        let mut settings = store.settings().unwrap();
        settings.vault_path = Some(vault.to_string_lossy().into_owned());
        store.save_settings(&settings).unwrap();
        (dir, store)
    }

    #[test]
    #[ignore = "needs phase3-storage"]
    fn custom_recipe_crud_and_run_persistence_do_not_touch_notes() {
        let (_dir, store) = test_store();

        let draft = validate_draft(&RecipeDraft {
            name: "Sales Recap".into(),
            instructions: "List buyer objections with citations.".into(),
            output_format: RecipeFormat::Markdown,
        })
        .unwrap();
        let created = store.create_recipe(&draft).unwrap();
        assert!(!created.built_in);
        assert!(!is_built_in_id(&created.id));

        let mut all = built_in_recipes();
        all.extend(store.list_custom_recipes().unwrap());
        assert_eq!(all.len(), 5);
        assert_eq!(all[0].id, "builtin:follow_up_email");
        assert_eq!(all[4].id, created.id);

        let updated = store
            .update_recipe(
                &created.id,
                &RecipeDraft {
                    name: "Sales Recap v2".into(),
                    instructions: "List objections and next steps.".into(),
                    output_format: RecipeFormat::PlainText,
                },
            )
            .unwrap();
        assert_eq!(updated.name, "Sales Recap v2");
        assert_eq!(updated.output_format, RecipeFormat::PlainText);

        let meeting = store
            .create_meeting(Some("Discovery Call"), MeetingStatus::Ready)
            .unwrap();
        store
            .save_raw_notes(&meeting.id, "- raw line", &[])
            .unwrap();
        store
            .save_enhanced_notes(&meeting.id, "- enhanced line [00:05]")
            .unwrap();

        let run = store
            .save_recipe_run(&NewRecipeRun {
                meeting_id: meeting.id.clone(),
                recipe_id: BUILT_IN_EXECUTIVE_SUMMARY_ID.into(),
                recipe_name: "Executive Summary".into(),
                output_format: RecipeFormat::Markdown,
                output: "## Outcome\nGood call [00:05].".into(),
                llm_provider: LlmProviderKind::Ollama,
                llm_model: "llama3.2".into(),
            })
            .unwrap();

        let runs = store.list_recipe_runs(&meeting.id).unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].id, run.id);

        // Saving a recipe run never modifies raw or enhanced notes.
        let detail = store.meeting(&meeting.id).unwrap();
        assert_eq!(detail.raw_notes, "- raw line");
        assert_eq!(
            detail.enhanced_notes.as_deref(),
            Some("- enhanced line [00:05]")
        );

        store.delete_recipe_run(&run.id).unwrap();
        assert!(store.list_recipe_runs(&meeting.id).unwrap().is_empty());

        store.delete_recipe(&created.id).unwrap();
        assert!(store.list_custom_recipes().unwrap().is_empty());
    }
}
