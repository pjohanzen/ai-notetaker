//! What happens around a finished meeting: naming speakers, indexing it for memory,
//! extracting commitments, and answering questions across meetings.

use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, State};

use crate::{
    commands::{AppState, blocking},
    contracts::{
        ApiKey, AppError, AppResult, ChatTurn, Commitment, CommitmentDraft, CommitmentFilter,
        CommitmentHubFilter, CommitmentHubPage, CommitmentStatus, EmbeddingProviderKind,
        LlmProviderKind, LlmRequest, MeetingDetail, MeetingInsights, MeetingSpeaker, MeetingStatus,
        MemoryAnswer, MemoryStatus, ModelId, PrivacyMode, RetrievalMode, SecretId, Settings,
        Speaker, SpeakerMatchState, SpeakerTarget, event,
    },
    llm::{self, Prompt},
    memory::{self, EmbeddingConfig},
    privacy, secrets, speakers,
};

const PASSAGES_PER_ANSWER: usize = 12;
const MAX_ANSWER_TOKENS: u32 = 2_048;
const MAX_COMMITMENT_TOKENS: u32 = 2_048;

fn announce(app: &AppHandle, meeting_id: &str, warning: Option<String>) {
    let _ = app.emit(
        event::MEETING_INSIGHTS,
        MeetingInsights {
            meeting_id: meeting_id.to_owned(),
            warning,
        },
    );
}

/// Shows known people by name wherever a transcript is given to a language model.
pub fn with_speaker_names(mut detail: MeetingDetail) -> MeetingDetail {
    for segment in &mut detail.segments {
        let named = detail.speakers.iter().find(|speaker| {
            speaker.label == segment.speaker_label
                && matches!(
                    speaker.state,
                    SpeakerMatchState::Auto | SpeakerMatchState::Confirmed
                )
        });
        if let Some(name) = named.and_then(|speaker| speaker.speaker_name.as_ref()) {
            segment.speaker_label.clone_from(name);
        }
    }
    detail
}

// ----------------------------------------------------------- embeddings

/// The embedding setup in force, or why there is none.
fn embedding_config(settings: &Settings) -> Result<EmbeddingConfig, String> {
    if settings.embedding_provider == EmbeddingProviderKind::None {
        return Err("Semantic search is off. Choose an embedding model in Settings.".into());
    }
    let build = || -> AppResult<EmbeddingConfig> {
        privacy::check_embeddings(
            settings.privacy_mode,
            settings.embedding_provider,
            settings.embedding_base_url.as_deref(),
            &settings.embedding_model,
        )?;
        Ok(EmbeddingConfig {
            provider: memory::embedding_provider(settings.embedding_provider)?,
            api_key: match settings.embedding_provider {
                EmbeddingProviderKind::OpenaiCompatible => secrets::load(SecretId::Embeddings)?,
                _ => None,
            },
            base_url: settings.embedding_base_url.clone(),
            model: settings.embedding_model.clone(),
            local: privacy::check_embeddings(
                PrivacyMode::LocalOnly,
                settings.embedding_provider,
                settings.embedding_base_url.as_deref(),
                &settings.embedding_model,
            )
            .is_ok(),
        })
    };
    build().map_err(|error| error.to_string())
}

/// Embeds whatever is waiting. Being switched off is normal, not a warning.
async fn embed_waiting(state: &AppState) -> Option<String> {
    let settings = state.store.settings().ok()?;
    let config = embedding_config(&settings).ok()?;
    memory::embed_pending(&state.store, &config)
        .await
        .err()
        .map(|error| format!("Semantic search is not up to date: {error}"))
}

// ----------------------------------------------------- after a meeting

/// Names speakers, then indexes the meeting. Runs in the background after a recording or
/// import; `insights` keeps it from overlapping an audio purge.
pub fn process_meeting(app: &AppHandle, meeting_id: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let _running = state.insights.lock().await;
        let mut warning = None;

        if let Some(model) = state.models.installed_path(ModelId::VoiceEmbedding) {
            let (store, helper) = (Arc::clone(&state.store), Arc::clone(&state.voice));
            let id = meeting_id.clone();
            let analyzed =
                blocking(move || speakers::analyze_meeting(&store, &helper, &model, &id)).await;
            if let Err(error) = analyzed {
                warning = Some(format!("Speakers were not recognized: {error}"));
            }
        }
        if let Err(error) = reindex(&state, &meeting_id).await {
            warning = Some(format!("This meeting is not searchable in memory: {error}"));
        }
        announce(&app, &meeting_id, warning.or(embed_waiting(&state).await));
    });
}

/// Catches up on meetings from before memory existed.
pub fn index_backlog(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let _running = state.insights.lock().await;
        let store = Arc::clone(&state.store);
        if let Err(error) = blocking(move || memory::index_missing(&store)).await {
            eprintln!("memory: could not index earlier meetings: {error}");
        }
        if let Some(warning) = embed_waiting(&state).await {
            eprintln!("memory: {warning}");
        }
    });
}

async fn reindex(state: &AppState, meeting_id: &str) -> AppResult<()> {
    let (store, id) = (Arc::clone(&state.store), meeting_id.to_owned());
    blocking(move || memory::index_meeting(&store, &id)).await
}

/// Keeps memory in step with notes edited after a meeting. Queued behind `insights`, so the
/// last save always wins. New text is found by keyword until the next embedding run.
pub fn notes_edited(app: &AppHandle, meeting_id: String) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let _running = state.insights.lock().await;
        // A meeting still being recorded or imported is indexed when it finishes.
        let finished = state.store.meeting(&meeting_id).is_ok_and(|detail| {
            matches!(
                detail.meeting.status,
                MeetingStatus::Ready | MeetingStatus::Failed
            )
        });
        if !finished {
            return;
        }
        if let Err(error) = reindex(&state, &meeting_id).await {
            eprintln!("memory: could not index edited notes: {error}");
        }
    });
}

/// Keeps memory in step with a meeting file edited in another app. The chunks are rebuilt at
/// once (no network). A Local-Only meeting is never followed by an embedding run, whatever the
/// embedding provider; for other meetings the usual run follows, which itself leaves Local-Only
/// chunks out for any provider off this Mac.
pub fn notes_edited_outside(app: &AppHandle, meeting_id: String, local_only: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let _running = state.insights.lock().await;
        // A meeting still being recorded or imported is indexed when it finishes.
        let finished = state.store.meeting(&meeting_id).is_ok_and(|detail| {
            matches!(
                detail.meeting.status,
                MeetingStatus::Ready | MeetingStatus::Failed
            )
        });
        if !finished {
            return;
        }
        if let Err(error) = reindex(&state, &meeting_id).await {
            eprintln!("memory: could not index notes edited in another app: {error}");
            return;
        }
        if !local_only && let Some(warning) = embed_waiting(&state).await {
            eprintln!("memory: {warning}");
        }
    });
}

/// Names are part of what memory searches, so a changed or forgotten name has to reach the
/// index as well.
fn refresh_names(app: &AppHandle, meeting_ids: Vec<String>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let _running = state.insights.lock().await;
        for id in &meeting_ids {
            let warning = reindex(&state, id)
                .await
                .err()
                .map(|error| format!("Memory still has the old name: {error}"));
            announce(&app, id, warning);
        }
        if let Some(warning) = embed_waiting(&state).await {
            eprintln!("memory: {warning}");
        }
    });
}

/// After enhancement: extracts commitments and indexes the new notes. The notes are already
/// saved, so a failure here is only a warning.
pub fn follow_up_enhancement(app: &AppHandle, meeting_id: String, allow_cloud: bool) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let extract = async {
            let settings = state.store.settings_for(&[&meeting_id])?;
            let detail = with_speaker_names(state.store.meeting(&meeting_id)?);
            let prompt = memory::build_commitments_prompt(&detail)?;
            let response = complete(&settings, prompt, MAX_COMMITMENT_TOKENS, allow_cloud).await?;
            let drafts = memory::parse_commitments(&response, &detail)?;
            state
                .store
                .replace_extracted_commitments(&meeting_id, &drafts)
        };
        let mut warning = extract
            .await
            .err()
            .map(|error| format!("Commitments were not extracted: {error}"));

        let _running = state.insights.lock().await;
        if let Err(error) = reindex(&state, &meeting_id).await {
            warning = Some(format!("These notes are not searchable in memory: {error}"));
        }
        announce(&app, &meeting_id, warning.or(embed_waiting(&state).await));
    });
}

// ------------------------------------------------------------------ llm

/// The one path to a language model. Checks privacy before reading a key.
pub async fn complete(
    settings: &Settings,
    prompt: Prompt,
    max_output_tokens: u32,
    allow_cloud: bool,
) -> AppResult<String> {
    if settings.llm_model.trim().is_empty() {
        return Err(AppError::InvalidInput(
            "Choose a language model in Settings first.".into(),
        ));
    }
    privacy::check_llm(
        settings.privacy_mode,
        settings.llm_provider,
        settings.llm_base_url.as_deref(),
        &settings.llm_model,
        allow_cloud,
    )?;
    llm::provider(settings.llm_provider)?
        .complete(LlmRequest {
            api_key: llm_key(settings.llm_provider)?,
            base_url: settings.llm_base_url.clone(),
            model: settings.llm_model.clone(),
            system: prompt.system,
            user: prompt.user,
            max_output_tokens,
        })
        .await
}

fn llm_key(provider: LlmProviderKind) -> AppResult<Option<ApiKey>> {
    match provider {
        LlmProviderKind::Anthropic => secrets::load(SecretId::Anthropic)?
            .map(Some)
            .ok_or_else(|| AppError::MissingApiKey("Add an Anthropic API key in Settings.".into())),
        // Local OpenAI-compatible servers often need no key; hosted ones reject the call.
        LlmProviderKind::OpenaiCompatible => secrets::load(SecretId::OpenaiCompatible),
        LlmProviderKind::Ollama => Ok(None),
    }
}

// --------------------------------------------------------------- memory

#[tauri::command]
pub async fn ask_memory(
    state: State<'_, AppState>,
    question: String,
    history: Vec<ChatTurn>,
    allow_cloud: bool,
    space: Option<String>,
) -> AppResult<MemoryAnswer> {
    let settings = state.store.settings()?;
    let config = embedding_config(&settings).ok();
    let retrieval = memory::retrieve(
        &state.store,
        &question,
        config.as_ref(),
        PASSAGES_PER_ANSWER,
        space.as_deref(),
    )
    .await?;
    if retrieval.passages.is_empty() {
        return Ok(MemoryAnswer {
            text: "Nothing in your meetings matches that question.".into(),
            citations: Vec::new(),
            grounded: false,
            mode: retrieval.mode,
        });
    }
    let prompt = memory::build_answer_prompt(&question, &history, &retrieval)?;
    let sources: Vec<&str> = retrieval
        .passages
        .iter()
        .map(|passage| passage.citation.meeting_id.as_str())
        .collect();
    let settings = state.store.settings_for(&sources)?;
    let response = complete(&settings, prompt, MAX_ANSWER_TOKENS, allow_cloud).await?;
    memory::parse_answer(&response, &retrieval)
}

#[tauri::command(async)]
pub fn memory_status(state: State<'_, AppState>) -> AppResult<MemoryStatus> {
    let settings = state.store.settings()?;
    let config = embedding_config(&settings);
    let (chunks, embedded) = match &config {
        Ok(config) => state
            .store
            .memory_counts(Some(&config.model), config.local)?,
        Err(_) => state.store.memory_counts(None, true)?,
    };
    let reason = match config {
        Err(reason) => Some(reason),
        Ok(_) if embedded == 0 && chunks > 0 => Some("Your meetings are not embedded yet.".into()),
        Ok(_) => None,
    };
    Ok(MemoryStatus {
        chunks,
        embedded,
        mode: if reason.is_none() {
            RetrievalMode::Hybrid
        } else {
            RetrievalMode::KeywordOnly
        },
        reason,
    })
}

/// Embeds anything waiting, for example after choosing a new embedding model.
#[tauri::command]
pub async fn update_memory(app: AppHandle, state: State<'_, AppState>) -> AppResult<MemoryStatus> {
    {
        let _running = state.insights.lock().await;
        let settings = state.store.settings()?;
        if let Ok(config) = embedding_config(&settings) {
            memory::embed_pending(&state.store, &config).await?;
        }
    }
    memory_status(app.state())
}

#[tauri::command(async)]
pub fn list_commitments(
    state: State<'_, AppState>,
    filter: CommitmentFilter,
) -> AppResult<Vec<Commitment>> {
    state.store.list_commitments(&filter)
}

#[tauri::command(async)]
pub fn list_commitments_hub(
    state: State<'_, AppState>,
    filter: CommitmentHubFilter,
) -> AppResult<CommitmentHubPage> {
    state.store.list_commitments_hub(&filter)
}

#[tauri::command(async)]
pub fn create_commitment(
    state: State<'_, AppState>,
    meeting_id: String,
    draft: CommitmentDraft,
) -> AppResult<Commitment> {
    state.store.create_commitment(&meeting_id, &draft)
}

#[tauri::command(async)]
pub fn update_commitment(
    state: State<'_, AppState>,
    id: String,
    draft: CommitmentDraft,
) -> AppResult<Commitment> {
    state.store.update_commitment(&id, &draft)
}

#[tauri::command(async)]
pub fn set_commitment_status(
    state: State<'_, AppState>,
    id: String,
    status: CommitmentStatus,
) -> AppResult<Commitment> {
    state.store.set_commitment_status(&id, status)
}

#[tauri::command(async)]
pub fn delete_commitment(state: State<'_, AppState>, id: String) -> AppResult<()> {
    state.store.delete_commitment(&id)
}

// ------------------------------------------------------------- speakers

#[tauri::command(async)]
pub fn list_speakers(state: State<'_, AppState>) -> AppResult<Vec<Speaker>> {
    state.store.list_speakers()
}

#[tauri::command(async)]
pub fn assign_speaker(
    app: AppHandle,
    state: State<'_, AppState>,
    meeting_id: String,
    label: String,
    target: SpeakerTarget,
) -> AppResult<Vec<MeetingSpeaker>> {
    state.store.assign_speaker(&meeting_id, &label, &target)?;
    refresh_names(&app, vec![meeting_id.clone()]);
    Ok(state.store.meeting(&meeting_id)?.speakers)
}

#[tauri::command(async)]
pub fn clear_speaker(
    app: AppHandle,
    state: State<'_, AppState>,
    meeting_id: String,
    label: String,
) -> AppResult<Vec<MeetingSpeaker>> {
    state.store.clear_speaker(&meeting_id, &label)?;
    refresh_names(&app, vec![meeting_id.clone()]);
    Ok(state.store.meeting(&meeting_id)?.speakers)
}

#[tauri::command(async)]
pub fn dismiss_speaker(
    state: State<'_, AppState>,
    meeting_id: String,
    label: String,
) -> AppResult<Vec<MeetingSpeaker>> {
    state.store.dismiss_speaker(&meeting_id, &label)?;
    Ok(state.store.meeting(&meeting_id)?.speakers)
}

#[tauri::command(async)]
pub fn rename_speaker(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> AppResult<Vec<Speaker>> {
    state.store.rename_speaker(&id, &name)?;
    refresh_names(&app, state.store.meetings_with_speaker(&id)?);
    state.store.list_speakers()
}

#[tauri::command(async)]
pub fn merge_speakers(
    app: AppHandle,
    state: State<'_, AppState>,
    from: String,
    into: String,
) -> AppResult<Vec<Speaker>> {
    let affected = state.store.meetings_with_speaker(&from)?;
    state.store.merge_speakers(&from, &into)?;
    refresh_names(&app, affected);
    state.store.list_speakers()
}

#[tauri::command(async)]
pub fn delete_speaker(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> AppResult<Vec<Speaker>> {
    let affected = state.store.meetings_with_speaker(&id)?;
    state.store.delete_speaker(&id)?;
    refresh_names(&app, affected);
    state.store.list_speakers()
}

#[tauri::command(async)]
pub fn delete_voiceprints(state: State<'_, AppState>, id: String) -> AppResult<Vec<Speaker>> {
    state.store.delete_voiceprints(&id)?;
    state.store.list_speakers()
}
