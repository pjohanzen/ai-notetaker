//! SQLite connection setup, schema migrations, settings persistence, and row helpers.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension, Transaction, params};

use crate::contracts::{
    AnchorDraft, AppError, AppResult, AudioLayout, AudioRetention, DEFAULT_DISCLOSURE_NOTICE,
    DISCLOSURE_NOTICE_MAX_CHARS, EmbeddingProviderKind, LlmProviderKind, LocalSttEngine, Meeting,
    MeetingKind, MeetingStatus, ModelId, NoteAnchor, PrivacyMode, STT_LANGUAGES, SegmentDraft,
    Settings, Track, TranscriptSegment, VoiceTypingMode,
};

use super::spaces::SpacePath;

/// Applied in order; the database's `user_version` is how many it has.
const MIGRATIONS: [&str; 6] = [
    include_str!("../../migrations/0001_init.sql"),
    include_str!("../../migrations/0002_phase2_memory_calendar.sql"),
    include_str!("../../migrations/0003_local_only_meetings.sql"),
    include_str!("../../migrations/0004_phase3_workflows.sql"),
    include_str!("../../migrations/0005_phase4_spaces_glossary_inbox.sql"),
    include_str!("../../migrations/0006_phase6_voice_memos.sql"),
];
const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);
/// Negative value sets the page cache in KiB (~2 MiB).
const CACHE_SIZE_KIB: i64 = -2048;

const KEY_VAULT_PATH: &str = "vault_path";
const KEY_STT_MODEL: &str = "stt_model";
const KEY_LLM_PROVIDER: &str = "llm_provider";
const KEY_LLM_BASE_URL: &str = "llm_base_url";
const KEY_LLM_MODEL: &str = "llm_model";
const KEY_AUDIO_RETENTION: &str = "audio_retention";
const KEY_PRIVACY_MODE: &str = "privacy_mode";
const KEY_WHISPER_MODEL: &str = "whisper_model";
const KEY_LOCAL_STT_ENGINE: &str = "local_stt_engine";
const KEY_EMBEDDING_PROVIDER: &str = "embedding_provider";
const KEY_EMBEDDING_BASE_URL: &str = "embedding_base_url";
const KEY_EMBEDDING_MODEL: &str = "embedding_model";
const KEY_MCP_ALLOW_LOCAL_ONLY: &str = "mcp_allow_local_only";
const KEY_VOICE_STRICTNESS: &str = "voice_strictness";
const KEY_COPILOT_ENABLED: &str = "copilot_enabled";
const KEY_TRAY_ENABLED: &str = "tray_enabled";
const KEY_KEEP_RUNNING_IN_TRAY: &str = "keep_running_in_tray";
const KEY_MEETING_DETECTION: &str = "meeting_detection_enabled";
const KEY_GLOBAL_HOTKEY: &str = "global_hotkey";
const KEY_STT_LANGUAGE: &str = "stt_language";
const KEY_ECHO_SUPPRESSION: &str = "echo_suppression";
const KEY_DISCLOSURE_NOTICE: &str = "disclosure_notice";
const KEY_INBOX_ENABLED: &str = "inbox_enabled";
const KEY_INBOX_PATH: &str = "inbox_path";
const KEY_INBOX_SPACE: &str = "inbox_space";
const KEY_INBOX_LOCAL_ONLY: &str = "inbox_local_only";
const KEY_INBOX_AFTER_IMPORT: &str = "inbox_after_import";
const KEY_VOICE_MEMO_SPACE: &str = "voice_memo_space";
const KEY_VOICE_TYPING_ENABLED: &str = "voice_typing_enabled";
const KEY_VOICE_TYPING_HOTKEY: &str = "voice_typing_hotkey";
const KEY_VOICE_TYPING_MODE: &str = "voice_typing_mode";
const KEY_VOICE_TYPING_ENGINE: &str = "voice_typing_engine";

pub(crate) fn storage_err(err: impl std::fmt::Display) -> AppError {
    AppError::Storage(err.to_string())
}

pub(crate) fn open_and_migrate(db_path: &Path) -> AppResult<Connection> {
    if let Some(parent) = db_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| {
            AppError::Storage(format!(
                "Could not create database folder {}: {e}",
                parent.display()
            ))
        })?;
    }

    let mut conn = Connection::open(db_path)
        .map_err(|e| AppError::Storage(format!("Could not open {}: {e}", db_path.display())))?;

    conn.busy_timeout(BUSY_TIMEOUT).map_err(storage_err)?;
    conn.pragma_update(None, "journal_mode", "WAL")
        .map_err(storage_err)?;
    conn.pragma_update(None, "synchronous", "NORMAL")
        .map_err(storage_err)?;
    conn.pragma_update(None, "foreign_keys", "ON")
        .map_err(storage_err)?;
    conn.pragma_update(None, "cache_size", CACHE_SIZE_KIB)
        .map_err(storage_err)?;

    let tx = conn.transaction().map_err(storage_err)?;
    let version: i64 = tx
        .pragma_query_one(None, "user_version")
        .map_err(storage_err)?;

    if version > SCHEMA_VERSION {
        return Err(AppError::Storage(format!(
            "Database schema version {version} is newer than this app supports ({SCHEMA_VERSION})."
        )));
    }
    let applied = usize::try_from(version).map_err(storage_err)?;
    if applied < MIGRATIONS.len() {
        for migration in &MIGRATIONS[applied..] {
            tx.execute_batch(migration).map_err(storage_err)?;
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)
            .map_err(storage_err)?;
    }
    tx.commit().map_err(storage_err)?;

    Ok(conn)
}

/// For a second process, such as the MCP server: never migrates and never writes. The app
/// must have created and migrated the database first.
pub(crate) fn open_read_only(db_path: &Path) -> AppResult<Connection> {
    if !db_path.is_file() {
        return Err(AppError::NotFound(
            "AI Notetaker has no meetings database yet. Open the app once, then try again.".into(),
        ));
    }
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| AppError::Storage(format!("Could not open {}: {e}", db_path.display())))?;
    conn.busy_timeout(BUSY_TIMEOUT).map_err(storage_err)?;
    conn.pragma_update(None, "query_only", true)
        .map_err(storage_err)?;
    conn.pragma_update(None, "cache_size", CACHE_SIZE_KIB)
        .map_err(storage_err)?;
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(storage_err)?;
    if version != SCHEMA_VERSION {
        return Err(AppError::Storage(
            "The meetings database belongs to a different version of AI Notetaker. Open the app once so it can update, then try again.".into(),
        ));
    }
    Ok(conn)
}

// ---------------------------------------------------------------- enums

pub(crate) fn status_to_str(status: MeetingStatus) -> &'static str {
    match status {
        MeetingStatus::Recording => "recording",
        MeetingStatus::Processing => "processing",
        MeetingStatus::Ready => "ready",
        MeetingStatus::Failed => "failed",
    }
}

pub(crate) fn status_from_str(value: &str) -> AppResult<MeetingStatus> {
    match value {
        "recording" => Ok(MeetingStatus::Recording),
        "processing" => Ok(MeetingStatus::Processing),
        "ready" => Ok(MeetingStatus::Ready),
        "failed" => Ok(MeetingStatus::Failed),
        other => Err(AppError::Storage(format!(
            "Unknown meeting status in database: {other}"
        ))),
    }
}

fn kind_to_str(kind: MeetingKind) -> &'static str {
    match kind {
        MeetingKind::Meeting => "meeting",
        MeetingKind::VoiceMemo => "voice_memo",
    }
}

fn track_to_str(track: Track) -> &'static str {
    match track {
        Track::Me => "me",
        Track::Others => "others",
    }
}

fn track_from_str(value: &str) -> AppResult<Track> {
    match value {
        "me" => Ok(Track::Me),
        "others" => Ok(Track::Others),
        other => Err(AppError::Storage(format!(
            "Unknown transcript track in database: {other}"
        ))),
    }
}

fn provider_to_str(provider: LlmProviderKind) -> &'static str {
    match provider {
        LlmProviderKind::Anthropic => "anthropic",
        LlmProviderKind::OpenaiCompatible => "openai_compatible",
        LlmProviderKind::Ollama => "ollama",
    }
}

fn provider_from_str(value: &str) -> Option<LlmProviderKind> {
    match value {
        "anthropic" => Some(LlmProviderKind::Anthropic),
        "openai_compatible" => Some(LlmProviderKind::OpenaiCompatible),
        "ollama" => Some(LlmProviderKind::Ollama),
        _ => None,
    }
}

fn retention_to_str(retention: AudioRetention) -> &'static str {
    match retention {
        AudioRetention::Days7 => "days_7",
        AudioRetention::Days14 => "days_14",
        AudioRetention::Days30 => "days_30",
        AudioRetention::AfterEnhancement => "after_enhancement",
    }
}

fn retention_from_str(value: &str) -> Option<AudioRetention> {
    match value {
        "days_7" => Some(AudioRetention::Days7),
        "days_14" => Some(AudioRetention::Days14),
        "days_30" => Some(AudioRetention::Days30),
        "after_enhancement" => Some(AudioRetention::AfterEnhancement),
        _ => None,
    }
}

/// Stores an enum setting under the same name it has over IPC.
fn setting_name(value: impl serde::Serialize) -> AppResult<String> {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => Ok(name),
        _ => Err(AppError::Storage("A setting could not be stored.".into())),
    }
}

fn setting_from_name<T: serde::de::DeserializeOwned>(name: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(name.trim().to_owned())).ok()
}

// ---------------------------------------------------------------- settings

pub(crate) fn read_settings(conn: &Connection) -> AppResult<Settings> {
    let mut settings = Settings::default();
    let mut stmt = conn
        .prepare_cached("SELECT key, value FROM settings")
        .map_err(storage_err)?;
    let rows = stmt
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(storage_err)?;

    for row in rows {
        let (key, value) = row.map_err(storage_err)?;
        match key.as_str() {
            KEY_VAULT_PATH => {
                if !value.trim().is_empty() {
                    settings.vault_path = Some(value);
                }
            }
            KEY_STT_MODEL => {
                if !value.trim().is_empty() {
                    settings.stt_model = value;
                }
            }
            KEY_LLM_PROVIDER => {
                if let Some(provider) = provider_from_str(value.trim()) {
                    settings.llm_provider = provider;
                }
            }
            KEY_LLM_BASE_URL => {
                if !value.trim().is_empty() {
                    settings.llm_base_url = Some(value);
                }
            }
            KEY_LLM_MODEL => settings.llm_model = value,
            KEY_AUDIO_RETENTION => {
                if let Some(retention) = retention_from_str(value.trim()) {
                    settings.audio_retention = retention;
                }
            }
            KEY_PRIVACY_MODE => {
                // An unreadable value must not quietly allow cloud calls.
                settings.privacy_mode = setting_from_name(&value).unwrap_or(PrivacyMode::LocalOnly);
            }
            KEY_WHISPER_MODEL => {
                if let Some(model) = setting_from_name(&value) {
                    settings.whisper_model = model;
                }
            }
            // An unreadable value falls back to Whisper.
            KEY_LOCAL_STT_ENGINE => {
                settings.local_stt_engine =
                    setting_from_name(&value).unwrap_or(LocalSttEngine::Whisper);
            }
            KEY_EMBEDDING_PROVIDER => {
                if let Some(provider) = setting_from_name(&value) {
                    settings.embedding_provider = provider;
                }
            }
            KEY_EMBEDDING_BASE_URL => {
                if !value.trim().is_empty() {
                    settings.embedding_base_url = Some(value);
                }
            }
            KEY_EMBEDDING_MODEL => settings.embedding_model = value,
            // Anything but "true" keeps Local-Only meetings away from MCP clients.
            KEY_MCP_ALLOW_LOCAL_ONLY => settings.mcp_allow_local_only = value.trim() == "true",
            KEY_VOICE_STRICTNESS => {
                if let Some(strictness) = setting_from_name(&value) {
                    settings.voice_strictness = strictness;
                }
            }
            KEY_COPILOT_ENABLED => settings.copilot_enabled = value.trim() == "true",
            // On unless explicitly turned off.
            KEY_TRAY_ENABLED => settings.tray_enabled = value.trim() != "false",
            KEY_KEEP_RUNNING_IN_TRAY => settings.keep_running_in_tray = value.trim() == "true",
            KEY_MEETING_DETECTION => settings.meeting_detection_enabled = value.trim() != "false",
            // An unknown shortcut registers nothing.
            KEY_GLOBAL_HOTKEY => settings.global_hotkey = setting_from_name(&value),
            // An unknown language is detected instead.
            KEY_STT_LANGUAGE => {
                settings.stt_language = STT_LANGUAGES
                    .contains(&value.trim())
                    .then(|| value.trim().to_owned());
            }
            KEY_ECHO_SUPPRESSION => settings.echo_suppression = value.trim() == "true",
            KEY_DISCLOSURE_NOTICE => {
                if !value.trim().is_empty() {
                    settings.disclosure_notice = value;
                }
            }
            KEY_INBOX_ENABLED => settings.inbox_enabled = value.trim() == "true",
            KEY_INBOX_PATH => {
                if !value.trim().is_empty() {
                    settings.inbox_path = Some(value);
                }
            }
            KEY_INBOX_SPACE => settings.inbox_space = value,
            // An unreadable value must not quietly allow cloud calls.
            KEY_INBOX_LOCAL_ONLY => settings.inbox_local_only = value.trim() != "false",
            KEY_INBOX_AFTER_IMPORT => {
                if let Some(action) = setting_from_name(&value) {
                    settings.inbox_after_import = action;
                }
            }
            // An invalid Space path falls back to the vault folder itself.
            KEY_VOICE_MEMO_SPACE => {
                if let Ok(space) = SpacePath::parse(&value) {
                    settings.voice_memo_space = space.into_string();
                }
            }
            KEY_VOICE_TYPING_ENABLED => settings.voice_typing_enabled = value.trim() == "true",
            // An unknown shortcut registers nothing.
            KEY_VOICE_TYPING_HOTKEY => settings.voice_typing_hotkey = setting_from_name(&value),
            // An unreadable mode falls back to Toggle.
            KEY_VOICE_TYPING_MODE => {
                settings.voice_typing_mode =
                    setting_from_name(&value).unwrap_or(VoiceTypingMode::Toggle);
            }
            // `None` follows `local_stt_engine`; an unreadable engine does too.
            KEY_VOICE_TYPING_ENGINE => settings.voice_typing_engine = setting_from_name(&value),
            // Unknown keys are ignored so older/newer versions stay compatible.
            _ => {}
        }
    }
    Ok(settings)
}

pub(crate) fn normalize_and_validate_settings(
    settings: &Settings,
    audio_dir: &Path,
) -> AppResult<Settings> {
    let vault_path = match settings.vault_path.as_deref() {
        None => None,
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(AppError::InvalidInput("Vault path cannot be empty.".into()));
            }
            let path = Path::new(trimmed);
            if !path.is_absolute() {
                return Err(AppError::InvalidInput(format!(
                    "Vault path must be absolute: {trimmed}"
                )));
            }
            if !path.is_dir() {
                return Err(AppError::VaultMissing(format!(
                    "Vault folder does not exist: {trimmed}"
                )));
            }
            Some(trimmed.to_string())
        }
    };

    let stt_model = {
        let trimmed = settings.stt_model.trim();
        if trimmed.is_empty() {
            Settings::default().stt_model
        } else {
            trimmed.to_string()
        }
    };

    let trimmed_url = |url: &Option<String>| {
        url.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
    };
    let llm_base_url = trimmed_url(&settings.llm_base_url);

    if settings.whisper_model == ModelId::VoiceEmbedding {
        return Err(AppError::InvalidInput(
            "The voice model cannot transcribe. Choose a transcription model.".into(),
        ));
    }
    let embedding_model = settings.embedding_model.trim().to_string();
    if settings.embedding_provider != EmbeddingProviderKind::None && embedding_model.is_empty() {
        return Err(AppError::InvalidInput(
            "Enter an embedding model, or turn semantic search off.".into(),
        ));
    }

    let llm_model = settings.llm_model.trim().to_string();

    let stt_language = match settings.stt_language.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(code) if STT_LANGUAGES.contains(&code) => Some(code.to_owned()),
        Some(code) => {
            return Err(AppError::InvalidInput(format!(
                "\"{code}\" is not a transcription language this app offers."
            )));
        }
    };
    let notice = settings.disclosure_notice.trim();
    if notice.chars().count() > DISCLOSURE_NOTICE_MAX_CHARS {
        return Err(AppError::InvalidInput(format!(
            "Keep the disclosure notice under {DISCLOSURE_NOTICE_MAX_CHARS} characters."
        )));
    }
    let disclosure_notice = if notice.is_empty() {
        DEFAULT_DISCLOSURE_NOTICE.to_owned()
    } else {
        notice.to_owned()
    };
    let inbox_path = validate_inbox_path(
        settings.inbox_path.as_deref(),
        settings.inbox_enabled,
        vault_path.as_deref(),
        audio_dir,
    )?;
    let inbox_space = SpacePath::parse(&settings.inbox_space)?.into_string();
    let voice_memo_space = SpacePath::parse(&settings.voice_memo_space)?.into_string();

    Ok(Settings {
        vault_path,
        stt_model,
        llm_provider: settings.llm_provider,
        llm_base_url,
        llm_model,
        audio_retention: settings.audio_retention,
        privacy_mode: settings.privacy_mode,
        whisper_model: settings.whisper_model,
        local_stt_engine: settings.local_stt_engine,
        embedding_provider: settings.embedding_provider,
        embedding_base_url: trimmed_url(&settings.embedding_base_url),
        embedding_model,
        mcp_allow_local_only: settings.mcp_allow_local_only,
        voice_strictness: settings.voice_strictness,
        copilot_enabled: settings.copilot_enabled,
        tray_enabled: settings.tray_enabled,
        keep_running_in_tray: settings.keep_running_in_tray,
        meeting_detection_enabled: settings.meeting_detection_enabled,
        global_hotkey: settings.global_hotkey,
        stt_language,
        echo_suppression: settings.echo_suppression,
        disclosure_notice,
        inbox_enabled: settings.inbox_enabled,
        inbox_path,
        inbox_space,
        inbox_local_only: settings.inbox_local_only,
        inbox_after_import: settings.inbox_after_import,
        voice_memo_space,
        voice_typing_enabled: settings.voice_typing_enabled,
        voice_typing_hotkey: settings.voice_typing_hotkey,
        voice_typing_mode: settings.voice_typing_mode,
        voice_typing_engine: settings.voice_typing_engine,
    })
}

/// The folder may be gone for a while, on a disk or a cloud drive, so a missing one is accepted
/// here and looked for by the inbox.
fn validate_inbox_path(
    path: Option<&str>,
    enabled: bool,
    vault: Option<&str>,
    audio_dir: &Path,
) -> AppResult<Option<String>> {
    let Some(raw) = path.map(str::trim).filter(|path| !path.is_empty()) else {
        if enabled {
            return Err(AppError::InvalidInput(
                "Choose a folder for the Audio Inbox first.".into(),
            ));
        }
        return Ok(None);
    };
    let path = Path::new(raw);
    if !path.is_absolute() {
        return Err(AppError::InvalidInput(format!(
            "The Audio Inbox folder must be a full path: {raw}"
        )));
    }
    let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let inbox = real(path);
    // Meeting files and other people's audio in one folder would import what is not a memo, and
    // the inbox would show up as a Space.
    if vault.is_some_and(|vault| inbox.starts_with(real(Path::new(vault)))) {
        return Err(AppError::InvalidInput(
            "Choose a folder outside the vault for the Audio Inbox.".into(),
        ));
    }
    // Every import puts a recording here, which would be imported in turn.
    if !audio_dir.as_os_str().is_empty() && inbox.starts_with(real(audio_dir)) {
        return Err(AppError::InvalidInput(
            "Choose a folder other than the app's own recordings for the Audio Inbox.".into(),
        ));
    }
    Ok(Some(raw.to_owned()))
}

pub(crate) fn write_settings(conn: &mut Connection, settings: &Settings) -> AppResult<()> {
    let tx = conn.transaction().map_err(storage_err)?;
    set_or_delete(&tx, KEY_VAULT_PATH, settings.vault_path.as_deref())?;
    set_or_delete(&tx, KEY_STT_MODEL, Some(&settings.stt_model))?;
    set_or_delete(
        &tx,
        KEY_LLM_PROVIDER,
        Some(provider_to_str(settings.llm_provider)),
    )?;
    set_or_delete(&tx, KEY_LLM_BASE_URL, settings.llm_base_url.as_deref())?;
    set_or_delete(&tx, KEY_LLM_MODEL, Some(&settings.llm_model))?;
    set_or_delete(
        &tx,
        KEY_AUDIO_RETENTION,
        Some(retention_to_str(settings.audio_retention)),
    )?;
    for (key, value) in [
        (KEY_PRIVACY_MODE, setting_name(settings.privacy_mode)?),
        (KEY_WHISPER_MODEL, setting_name(settings.whisper_model)?),
        (
            KEY_LOCAL_STT_ENGINE,
            setting_name(settings.local_stt_engine)?,
        ),
        (
            KEY_EMBEDDING_PROVIDER,
            setting_name(settings.embedding_provider)?,
        ),
        (KEY_EMBEDDING_MODEL, settings.embedding_model.clone()),
        (
            KEY_MCP_ALLOW_LOCAL_ONLY,
            settings.mcp_allow_local_only.to_string(),
        ),
        (
            KEY_VOICE_STRICTNESS,
            setting_name(settings.voice_strictness)?,
        ),
        (KEY_COPILOT_ENABLED, settings.copilot_enabled.to_string()),
        (KEY_TRAY_ENABLED, settings.tray_enabled.to_string()),
        (
            KEY_KEEP_RUNNING_IN_TRAY,
            settings.keep_running_in_tray.to_string(),
        ),
        (
            KEY_MEETING_DETECTION,
            settings.meeting_detection_enabled.to_string(),
        ),
        (KEY_ECHO_SUPPRESSION, settings.echo_suppression.to_string()),
        (KEY_DISCLOSURE_NOTICE, settings.disclosure_notice.clone()),
        (KEY_INBOX_ENABLED, settings.inbox_enabled.to_string()),
        (KEY_INBOX_SPACE, settings.inbox_space.clone()),
        (KEY_INBOX_LOCAL_ONLY, settings.inbox_local_only.to_string()),
        (
            KEY_INBOX_AFTER_IMPORT,
            setting_name(settings.inbox_after_import)?,
        ),
        (KEY_VOICE_MEMO_SPACE, settings.voice_memo_space.clone()),
        (
            KEY_VOICE_TYPING_ENABLED,
            settings.voice_typing_enabled.to_string(),
        ),
        (
            KEY_VOICE_TYPING_MODE,
            setting_name(settings.voice_typing_mode)?,
        ),
    ] {
        set_or_delete(&tx, key, Some(&value))?;
    }
    set_or_delete(
        &tx,
        KEY_EMBEDDING_BASE_URL,
        settings.embedding_base_url.as_deref(),
    )?;
    let hotkey = settings.global_hotkey.map(setting_name).transpose()?;
    set_or_delete(&tx, KEY_GLOBAL_HOTKEY, hotkey.as_deref())?;
    let voice_typing_hotkey = settings.voice_typing_hotkey.map(setting_name).transpose()?;
    set_or_delete(&tx, KEY_VOICE_TYPING_HOTKEY, voice_typing_hotkey.as_deref())?;
    let voice_typing_engine = settings.voice_typing_engine.map(setting_name).transpose()?;
    set_or_delete(&tx, KEY_VOICE_TYPING_ENGINE, voice_typing_engine.as_deref())?;
    set_or_delete(&tx, KEY_STT_LANGUAGE, settings.stt_language.as_deref())?;
    set_or_delete(&tx, KEY_INBOX_PATH, settings.inbox_path.as_deref())?;
    tx.commit().map_err(storage_err)?;
    Ok(())
}

fn set_or_delete(tx: &Transaction<'_>, key: &str, value: Option<&str>) -> AppResult<()> {
    match value {
        Some(val) => {
            tx.prepare_cached(
                "INSERT INTO settings (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            )
            .map_err(storage_err)?
            .execute(params![key, val])
            .map_err(storage_err)?;
        }
        None => {
            tx.prepare_cached("DELETE FROM settings WHERE key = ?1")
                .map_err(storage_err)?
                .execute(params![key])
                .map_err(storage_err)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- meetings

fn meeting_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Meeting> {
    let duration_i64: i64 = row.get(3)?;
    let status_str: String = row.get(6)?;
    let status = status_from_str(&status_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            6,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                e.to_string(),
            )),
        )
    })?;
    Ok(Meeting {
        id: row.get(0)?,
        title: row.get(1)?,
        created_at: row.get(2)?,
        duration_sec: u32::try_from(duration_i64).unwrap_or(0),
        audio_path: row.get(4)?,
        audio_expires_at: row.get(5)?,
        status,
        vault_path: row.get(7)?,
        local_only: row.get(8)?,
        space: row.get(9)?,
        audio_layout: match row.get_ref(10)?.as_str()? {
            "me_others" => AudioLayout::MeOthers,
            _ => AudioLayout::Mixed,
        },
        kind: match row.get_ref(11)?.as_str()? {
            "voice_memo" => MeetingKind::VoiceMemo,
            _ => MeetingKind::Meeting,
        },
    })
}

pub(crate) fn get_meeting(conn: &Connection, id: &str) -> AppResult<Meeting> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, title, created_at, duration_sec, audio_path, audio_expires_at, status, vault_path,
                    local_only, space, audio_layout, kind
             FROM meetings WHERE id = ?1",
        )
        .map_err(storage_err)?;
    stmt.query_row(params![id], meeting_from_row)
        .optional()
        .map_err(storage_err)?
        .ok_or_else(|| AppError::NotFound(format!("Meeting not found: {id}")))
}

pub(crate) fn list_meetings(conn: &Connection) -> AppResult<Vec<Meeting>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, title, created_at, duration_sec, audio_path, audio_expires_at, status, vault_path,
                    local_only, space, audio_layout, kind
             FROM meetings ORDER BY created_at DESC, id DESC",
        )
        .map_err(storage_err)?;
    let rows = stmt.query_map([], meeting_from_row).map_err(storage_err)?;
    let mut meetings = Vec::new();
    for row in rows {
        meetings.push(row.map_err(storage_err)?);
    }
    Ok(meetings)
}

pub(crate) fn insert_meeting(conn: &Connection, meeting: &Meeting) -> AppResult<()> {
    conn.prepare_cached(
        "INSERT INTO meetings
            (id, title, created_at, duration_sec, audio_path, audio_expires_at, status, vault_path,
             local_only, space, audio_layout, kind)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
    )
    .map_err(storage_err)?
    .execute(params![
        meeting.id,
        meeting.title,
        meeting.created_at,
        i64::from(meeting.duration_sec),
        meeting.audio_path,
        meeting.audio_expires_at,
        status_to_str(meeting.status),
        meeting.vault_path,
        meeting.local_only,
        meeting.space,
        match meeting.audio_layout {
            AudioLayout::Mixed => "mixed",
            AudioLayout::MeOthers => "me_others",
        },
        kind_to_str(meeting.kind),
    ])
    .map_err(storage_err)?;
    Ok(())
}

pub(crate) fn update_meeting_metadata(conn: &Connection, meeting: &Meeting) -> AppResult<()> {
    let changed = conn
        .prepare_cached(
            "UPDATE meetings
             SET title = ?2, duration_sec = ?3, audio_path = ?4, audio_expires_at = ?5, status = ?6
             WHERE id = ?1",
        )
        .map_err(storage_err)?
        .execute(params![
            meeting.id,
            meeting.title,
            i64::from(meeting.duration_sec),
            meeting.audio_path,
            meeting.audio_expires_at,
            status_to_str(meeting.status),
        ])
        .map_err(storage_err)?;
    if changed == 0 {
        return Err(AppError::NotFound(format!(
            "Meeting not found: {}",
            meeting.id
        )));
    }
    Ok(())
}

pub(crate) fn delete_meeting_row(conn: &Connection, id: &str) -> AppResult<()> {
    let changed = conn
        .prepare_cached("DELETE FROM meetings WHERE id = ?1")
        .map_err(storage_err)?
        .execute(params![id])
        .map_err(storage_err)?;
    if changed == 0 {
        return Err(AppError::NotFound(format!("Meeting not found: {id}")));
    }
    Ok(())
}

pub(crate) fn list_with_audio_expiry(conn: &Connection) -> AppResult<Vec<Meeting>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, title, created_at, duration_sec, audio_path, audio_expires_at, status, vault_path,
                    local_only, space, audio_layout, kind
             FROM meetings WHERE audio_expires_at IS NOT NULL",
        )
        .map_err(storage_err)?;
    let rows = stmt.query_map([], meeting_from_row).map_err(storage_err)?;
    let mut meetings = Vec::new();
    for row in rows {
        meetings.push(row.map_err(storage_err)?);
    }
    Ok(meetings)
}

pub(crate) fn list_interrupted_meetings(conn: &Connection) -> AppResult<Vec<Meeting>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, title, created_at, duration_sec, audio_path, audio_expires_at, status, vault_path,
                    local_only, space, audio_layout, kind
             FROM meetings WHERE status IN ('recording', 'processing')",
        )
        .map_err(storage_err)?;
    let rows = stmt.query_map([], meeting_from_row).map_err(storage_err)?;
    let mut meetings = Vec::new();
    for row in rows {
        meetings.push(row.map_err(storage_err)?);
    }
    Ok(meetings)
}

// ---------------------------------------------------------------- segments & anchors

pub(crate) fn list_segments(
    conn: &Connection,
    meeting_id: &str,
) -> AppResult<Vec<TranscriptSegment>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, meeting_id, track, speaker_label, start_ms, end_ms, text, is_final
             FROM transcript_segments
             WHERE meeting_id = ?1
             ORDER BY start_ms ASC, rowid ASC",
        )
        .map_err(storage_err)?;
    let rows = stmt
        .query_map(params![meeting_id], |row| {
            let track_str: String = row.get(2)?;
            let track = track_from_str(&track_str).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    2,
                    rusqlite::types::Type::Text,
                    Box::new(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        e.to_string(),
                    )),
                )
            })?;
            let is_final_i64: i64 = row.get(7)?;
            Ok(TranscriptSegment {
                id: row.get(0)?,
                meeting_id: row.get(1)?,
                track,
                speaker_label: row.get(3)?,
                start_ms: row.get(4)?,
                end_ms: row.get(5)?,
                text: row.get(6)?,
                is_final: is_final_i64 != 0,
            })
        })
        .map_err(storage_err)?;
    let mut segments = Vec::new();
    for row in rows {
        segments.push(row.map_err(storage_err)?);
    }
    Ok(segments)
}

pub(crate) fn insert_segments(
    conn: &mut Connection,
    meeting_id: &str,
    drafts: &[SegmentDraft],
) -> AppResult<Vec<TranscriptSegment>> {
    if drafts.iter().any(|draft| !draft.is_final) {
        return Err(AppError::InvalidInput(
            "Only final transcript segments can be stored.".into(),
        ));
    }
    // Verify meeting exists before inserting.
    let _ = get_meeting(conn, meeting_id)?;
    if drafts.is_empty() {
        return Ok(Vec::new());
    }

    let tx = conn.transaction().map_err(storage_err)?;
    let stored = insert_segments_tx(&tx, meeting_id, drafts)?;
    tx.commit().map_err(storage_err)?;
    Ok(stored)
}

/// As `insert_segments`, inside the caller's transaction, for drafts already known to be final.
pub(crate) fn insert_segments_tx(
    tx: &Transaction<'_>,
    meeting_id: &str,
    drafts: &[SegmentDraft],
) -> AppResult<Vec<TranscriptSegment>> {
    let mut stmt = tx
        .prepare_cached(
            "INSERT INTO transcript_segments
                (id, meeting_id, track, speaker_label, start_ms, end_ms, text, is_final)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1)",
        )
        .map_err(storage_err)?;
    let mut stored = Vec::with_capacity(drafts.len());
    for draft in drafts {
        let id = uuid::Uuid::new_v4().to_string();
        stmt.execute(params![
            id,
            meeting_id,
            track_to_str(draft.track),
            draft.speaker_label,
            draft.start_ms,
            draft.end_ms,
            draft.text,
        ])
        .map_err(storage_err)?;
        stored.push(TranscriptSegment {
            id,
            meeting_id: meeting_id.to_string(),
            track: draft.track,
            speaker_label: draft.speaker_label.clone(),
            start_ms: draft.start_ms,
            end_ms: draft.end_ms,
            text: draft.text.clone(),
            is_final: true,
        });
    }
    Ok(stored)
}

pub(crate) fn list_anchors(conn: &Connection, meeting_id: &str) -> AppResult<Vec<NoteAnchor>> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT id, meeting_id, line_index, timestamp_ms
             FROM note_anchors
             WHERE meeting_id = ?1
             ORDER BY line_index ASC",
        )
        .map_err(storage_err)?;
    let rows = stmt
        .query_map(params![meeting_id], |row| {
            let line_i64: i64 = row.get(2)?;
            Ok(NoteAnchor {
                id: row.get(0)?,
                meeting_id: row.get(1)?,
                line_index: u32::try_from(line_i64).unwrap_or(0),
                timestamp_ms: row.get(3)?,
            })
        })
        .map_err(storage_err)?;
    let mut anchors = Vec::new();
    for row in rows {
        anchors.push(row.map_err(storage_err)?);
    }
    Ok(anchors)
}

pub(crate) fn validate_anchors(anchors: &[AnchorDraft]) -> AppResult<()> {
    let mut seen = std::collections::HashSet::with_capacity(anchors.len());
    for anchor in anchors {
        if anchor.timestamp_ms < 0 {
            return Err(AppError::InvalidInput(format!(
                "Anchor timestamp must be non-negative (line {}).",
                anchor.line_index
            )));
        }
        if !seen.insert(anchor.line_index) {
            return Err(AppError::InvalidInput(format!(
                "Duplicate anchor for line {}.",
                anchor.line_index
            )));
        }
    }
    Ok(())
}

pub(crate) fn replace_anchors_tx(
    tx: &Transaction<'_>,
    meeting_id: &str,
    anchors: &[AnchorDraft],
) -> AppResult<()> {
    tx.prepare_cached("DELETE FROM note_anchors WHERE meeting_id = ?1")
        .map_err(storage_err)?
        .execute(params![meeting_id])
        .map_err(storage_err)?;

    let mut stmt = tx
        .prepare_cached(
            "INSERT INTO note_anchors (id, meeting_id, line_index, timestamp_ms)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .map_err(storage_err)?;
    for anchor in anchors {
        let id = uuid::Uuid::new_v4().to_string();
        stmt.execute(params![
            id,
            meeting_id,
            i64::from(anchor.line_index),
            anchor.timestamp_ms,
        ])
        .map_err(storage_err)?;
    }
    Ok(())
}
