//! Read-only MCP tool definitions, argument validation, and database queries.
//!
//! Privacy rules enforced on every call:
//! - `settings.mcp_allow_local_only` is read on every call (defaulting to `false` on error).
//! - Local-Only meetings (`m.local_only = 1`) are filtered out in SQL before any `LIMIT`.
//! - Never calls `Store::meeting`, never reads vault files, audio, Keychain, or EventKit.
//! - Never returns recording paths, vault paths, voiceprints, embeddings, scores, or secrets.
//!   A meeting's `space` is relative to the vault. No join link is returned.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use chrono::{DateTime, Duration, Utc};
use rmcp::model::{CallToolResult, ContentBlock, JsonObject, Tool, ToolAnnotations};
use rusqlite::{OptionalExtension, params, params_from_iter, types::Value as SqlValue};
use serde::Serialize;
use serde_json::{Value, json};

use crate::calendar;
use crate::contracts::{
    AppError, AppResult, Attendee, CalendarEvent, Commitment, MeetingBrief, PastMeeting,
    SearchSource,
};
use crate::storage::{
    Store,
    spaces::{SpacePath, scope_json},
};

pub(crate) const TOOL_SEARCH_MEETINGS: &str = "search_meetings";
pub(crate) const TOOL_GET_MEETING: &str = "get_meeting";
pub(crate) const TOOL_LIST_COMMITMENTS: &str = "list_commitments";
pub(crate) const TOOL_LIST_SPEAKERS: &str = "list_speakers";
pub(crate) const TOOL_GET_UPCOMING_BRIEF: &str = "get_upcoming_brief";

pub(crate) const REQUIRED_TOOLS: [&str; 5] = [
    TOOL_SEARCH_MEETINGS,
    TOOL_GET_MEETING,
    TOOL_LIST_COMMITMENTS,
    TOOL_LIST_SPEAKERS,
    TOOL_GET_UPCOMING_BRIEF,
];

const SEARCH_QUERY_MAX_CHARS: usize = 200;
const SEARCH_LIMIT_DEFAULT: u32 = 10;
const SEARCH_LIMIT_MAX: u32 = 25;

const NOTE_MAX_CHARS: usize = 40_000;
const TRANSCRIPT_MAX_SEGMENTS: usize = 2_000;
const TRANSCRIPT_MAX_CHARS: usize = 120_000;

const COMMITMENTS_LIMIT_DEFAULT: u32 = 25;
const COMMITMENTS_LIMIT_MAX: u32 = 100;

const BRIEF_WINDOW_DEFAULT_HOURS: i64 = 4;
const BRIEF_WINDOW_MIN_HOURS: i64 = 1;
const BRIEF_WINDOW_MAX_HOURS: i64 = 24;
const CALENDAR_STALE_MINUTES: i64 = 30;

const NO_CALENDAR_NOTE: &str = "No calendar data yet: open AI Notetaker and allow calendar access.";

const SPACE_ARGUMENT: &str = "Only meetings in this Space: a folder inside the notes vault, such \
    as \"Clients/Acme\", together with the folders below it. \"\" means only the meetings in the \
    vault folder itself. Omit for all meetings. Use the `space` values these tools return.";
/// Says nothing about the input or about any folder on this Mac.
const BAD_SPACE: &str = "Argument 'space' must be a folder path relative to the vault, such as \
    \"Clients/Acme\", or \"\" for the vault folder itself.";

fn storage_err(err: impl std::fmt::Display) -> AppError {
    AppError::Storage(err.to_string())
}

fn read_only_annotations() -> ToolAnnotations {
    ToolAnnotations::new()
        .read_only(true)
        .destructive(false)
        .idempotent(true)
        .open_world(false)
}

fn schema_object(value: Value) -> Arc<JsonObject> {
    match value {
        Value::Object(map) => Arc::new(map),
        _ => Arc::new(JsonObject::new()),
    }
}

/// All five read-only tools exposed by the local MCP server.
pub(crate) fn tool_definitions() -> Vec<Tool> {
    let annotations = read_only_annotations();

    vec![
        Tool::new(
            TOOL_SEARCH_MEETINGS,
            "Search meeting titles, notes, and transcripts on this Mac by keyword.",
            schema_object(json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "minLength": 1,
                        "maxLength": SEARCH_QUERY_MAX_CHARS,
                        "description": "Keyword search query (1 to 200 characters)."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": SEARCH_LIMIT_MAX,
                        "default": SEARCH_LIMIT_DEFAULT,
                        "description": "Maximum number of hits to return (1 to 25, default 10)."
                    },
                    "space": { "type": "string", "description": SPACE_ARGUMENT }
                },
                "required": ["query"],
                "additionalProperties": false
            })),
        )
        .with_annotations(annotations.clone()),
        Tool::new(
            TOOL_GET_MEETING,
            "Get metadata, attendees, named speakers, notes, commitments, and optionally the transcript for one meeting.",
            schema_object(json!({
                "type": "object",
                "properties": {
                    "meeting_id": {
                        "type": "string",
                        "minLength": 1,
                        "description": "The meeting identifier."
                    },
                    "include_transcript": {
                        "type": "boolean",
                        "default": false,
                        "description": "Include final transcript segments (capped at 2,000 segments and 120,000 characters)."
                    }
                },
                "required": ["meeting_id"],
                "additionalProperties": false
            })),
        )
        .with_annotations(annotations.clone()),
        Tool::new(
            TOOL_LIST_COMMITMENTS,
            "List commitments extracted from or added to meetings, newest first.",
            schema_object(json!({
                "type": "object",
                "properties": {
                    "status": {
                        "type": "string",
                        "enum": ["open", "done", "all"],
                        "default": "open",
                        "description": "Filter by status: open, done, or all (default open)."
                    },
                    "owner": {
                        "type": "string",
                        "description": "Optional case-insensitive substring filter on the commitment owner."
                    },
                    "limit": {
                        "type": "integer",
                        "minimum": 1,
                        "maximum": COMMITMENTS_LIMIT_MAX,
                        "default": COMMITMENTS_LIMIT_DEFAULT,
                        "description": "Maximum number of commitments to return (1 to 100, default 25)."
                    },
                    "space": { "type": "string", "description": SPACE_ARGUMENT }
                },
                "required": [],
                "additionalProperties": false
            })),
        )
        .with_annotations(annotations.clone()),
        Tool::new(
            TOOL_LIST_SPEAKERS,
            "List named speakers seen in visible meetings, with meeting counts and latest meeting date.",
            schema_object(json!({
                "type": "object",
                "properties": {
                    "space": { "type": "string", "description": SPACE_ARGUMENT }
                },
                "required": [],
                "additionalProperties": false
            })),
        )
        .with_annotations(annotations.clone()),
        Tool::new(
            TOOL_GET_UPCOMING_BRIEF,
            "Get upcoming calendar events within a time window along with relevant past meetings and open commitments.",
            schema_object(json!({
                "type": "object",
                "properties": {
                    "window_hours": {
                        "type": "integer",
                        "minimum": BRIEF_WINDOW_MIN_HOURS,
                        "maximum": BRIEF_WINDOW_MAX_HOURS,
                        "default": BRIEF_WINDOW_DEFAULT_HOURS,
                        "description": "How many hours ahead to look for upcoming events (1 to 24, default 4)."
                    }
                },
                "required": [],
                "additionalProperties": false
            })),
        )
        .with_annotations(annotations),
    ]
}

/// Formats meeting time in milliseconds as `[MM:SS]` with uncapped minutes (e.g. `[75:30]`).
pub(crate) fn format_timestamp_ms(ms: i64) -> String {
    let total_sec = ms.max(0) / 1000;
    let minutes = total_sec / 60;
    let seconds = total_sec % 60;
    format!("[{minutes:02}:{seconds:02}]")
}

fn tool_error(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

fn tool_json<T: Serialize>(payload: &T) -> CallToolResult {
    match serde_json::to_value(payload) {
        Ok(value) => CallToolResult::structured(value),
        Err(err) => tool_error(format!("Failed to serialize tool output: {err}")),
    }
}

fn reject_unknown_keys(args: &JsonObject, allowed: &[&str]) -> Result<(), String> {
    for key in args.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(format!("Unknown argument '{key}'."));
        }
    }
    Ok(())
}

fn parse_limit(args: &JsonObject, key: &str, default: u32, max: u32) -> Result<u32, String> {
    let Some(val) = args.get(key) else {
        return Ok(default);
    };
    let Some(n) = val.as_i64() else {
        return Err(format!(
            "Argument '{key}' must be an integer between 1 and {max}."
        ));
    };
    if n < 1 {
        return Err(format!("Argument '{key}' must be at least 1."));
    }
    Ok(u32::try_from(n).unwrap_or(max).min(max))
}

fn parse_space(args: &JsonObject) -> Result<Option<SpacePath>, String> {
    let Some(value) = args.get("space") else {
        return Ok(None);
    };
    value
        .as_str()
        .and_then(|raw| SpacePath::parse(raw).ok())
        .map(Some)
        .ok_or_else(|| BAD_SPACE.to_owned())
}

/// The Space of each of these meetings that still exists.
fn spaces_of<'a>(
    store: &Store,
    meeting_ids: impl Iterator<Item = &'a str>,
) -> AppResult<HashMap<String, String>> {
    let ids = serde_json::to_string(&meeting_ids.collect::<Vec<_>>()).map_err(storage_err)?;
    store.with_conn(|conn| {
        let mut stmt = conn
            .prepare_cached(
                "SELECT id, space FROM meetings WHERE id IN (SELECT value FROM json_each(?1))",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map([&ids], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(storage_err)?;
        rows.collect::<Result<_, _>>().map_err(storage_err)
    })
}

fn truncate_chars(text: &str, max_chars: usize) -> (String, bool) {
    match text.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => (text[..byte_idx].to_owned(), true),
        None => (text.to_owned(), false),
    }
}

fn escape_like(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

fn include_local_only(store: &Store) -> bool {
    store
        .settings()
        .map(|s| s.mcp_allow_local_only)
        .unwrap_or(false)
}

/// Dispatches a tool call against `store` at `now`.
pub(crate) fn dispatch_tool(
    store: &Store,
    name: &str,
    arguments: Option<&JsonObject>,
    now: DateTime<Utc>,
) -> Option<CallToolResult> {
    let empty = JsonObject::new();
    let args = arguments.unwrap_or(&empty);
    let allow_local = include_local_only(store);

    match name {
        TOOL_SEARCH_MEETINGS => Some(run_search_meetings(store, args, allow_local)),
        TOOL_GET_MEETING => Some(run_get_meeting(store, args, allow_local)),
        TOOL_LIST_COMMITMENTS => Some(run_list_commitments(store, args, allow_local)),
        TOOL_LIST_SPEAKERS => Some(run_list_speakers(store, args, allow_local)),
        TOOL_GET_UPCOMING_BRIEF => Some(run_get_upcoming_brief(store, args, allow_local, now)),
        _ => None,
    }
}

// ------------------------------------------------------------ search_meetings

#[derive(Serialize)]
struct SearchMeetingsOutput {
    query: String,
    hits: Vec<SearchHitOutput>,
}

#[derive(Serialize)]
struct SearchHitOutput {
    meeting_id: String,
    title: String,
    created_at: String,
    space: String,
    source: SearchSource,
    snippet: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    start_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<String>,
}

fn run_search_meetings(store: &Store, args: &JsonObject, allow_local: bool) -> CallToolResult {
    if let Err(msg) = reject_unknown_keys(args, &["query", "limit", "space"]) {
        return tool_error(msg);
    }
    let Some(raw_query) = args.get("query").and_then(Value::as_str) else {
        return tool_error(
            "Argument 'query' is required and must be a string (1 to 200 characters).",
        );
    };
    let query = raw_query.trim();
    let char_count = query.chars().count();
    if char_count == 0 || char_count > SEARCH_QUERY_MAX_CHARS {
        return tool_error(format!(
            "Argument 'query' must be between 1 and {SEARCH_QUERY_MAX_CHARS} characters."
        ));
    }
    let limit = match parse_limit(args, "limit", SEARCH_LIMIT_DEFAULT, SEARCH_LIMIT_MAX) {
        Ok(limit) => limit,
        Err(msg) => return tool_error(msg),
    };
    let space = match parse_space(args) {
        Ok(space) => space,
        Err(msg) => return tool_error(msg),
    };

    let space = space.as_ref().map(SpacePath::as_str);
    let found = store
        .search_scoped(query, limit, allow_local, space)
        .and_then(|hits| {
            let spaces = spaces_of(store, hits.iter().map(|hit| hit.meeting_id.as_str()))?;
            Ok((hits, spaces))
        });
    let (hits, spaces) = match found {
        Ok(found) => found,
        Err(err) => return tool_error(err.to_string()),
    };

    let output = SearchMeetingsOutput {
        query: query.to_owned(),
        hits: hits
            .into_iter()
            .filter_map(|hit| {
                let space = spaces.get(&hit.meeting_id)?.clone();
                let snippet = hit.snippet.replace(['\u{E000}', '\u{E001}'], "**");
                let at = hit.start_ms.map(format_timestamp_ms);
                Some(SearchHitOutput {
                    meeting_id: hit.meeting_id,
                    title: hit.meeting_title,
                    created_at: hit.created_at,
                    space,
                    source: hit.source,
                    snippet,
                    start_ms: hit.start_ms,
                    at,
                })
            })
            .collect(),
    };
    tool_json(&output)
}

// ---------------------------------------------------------------- get_meeting

#[derive(Serialize)]
struct GetMeetingOutput {
    id: String,
    title: String,
    created_at: String,
    space: String,
    duration_sec: u32,
    status: String,
    local_only: bool,
    has_audio: bool,
    attendees: Vec<Attendee>,
    named_speakers: BTreeMap<String, String>,
    raw_notes: String,
    raw_notes_truncated: bool,
    enhanced_notes: Option<String>,
    enhanced_notes_truncated: bool,
    commitments: Vec<MeetingCommitmentOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transcript: Option<Vec<TranscriptSegmentOutput>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transcript_truncated: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    transcript_total_segments: Option<u64>,
}

#[derive(Serialize)]
struct MeetingCommitmentOutput {
    id: String,
    owner: Option<String>,
    text: String,
    status: String,
    due_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamp_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<String>,
    created_at: String,
}

#[derive(Serialize)]
struct TranscriptSegmentOutput {
    at: String,
    start_ms: i64,
    speaker: String,
    text: String,
}

fn run_get_meeting(store: &Store, args: &JsonObject, allow_local: bool) -> CallToolResult {
    if let Err(msg) = reject_unknown_keys(args, &["meeting_id", "include_transcript"]) {
        return tool_error(msg);
    }
    let Some(raw_id) = args.get("meeting_id").and_then(Value::as_str) else {
        return tool_error("Argument 'meeting_id' is required and must be a non-empty string.");
    };
    let meeting_id = raw_id.trim();
    if meeting_id.is_empty() {
        return tool_error("Argument 'meeting_id' cannot be empty.");
    }
    let include_transcript = match args.get("include_transcript") {
        None => false,
        Some(val) => match val.as_bool() {
            Some(b) => b,
            None => return tool_error("Argument 'include_transcript' must be a boolean."),
        },
    };

    let result: AppResult<Option<GetMeetingOutput>> = store.with_conn(|conn| {
        // Enforce local_only in SQL and never select audio_path or vault_path.
        type MeetingRow = (String, String, String, i64, String, bool, bool, String);
        let meeting_row: Option<MeetingRow> = conn
            .prepare_cached(
                "SELECT id, title, created_at, duration_sec, status, local_only,
                        (audio_path IS NOT NULL) AS has_audio, space
                 FROM meetings
                 WHERE id = ?1 AND (?2 OR local_only = 0)",
            )
            .map_err(storage_err)?
            .query_row(params![meeting_id, allow_local], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                ))
            })
            .optional()
            .map_err(storage_err)?;

        let Some((id, title, created_at, duration_i64, status, local_only, has_audio, space)) =
            meeting_row
        else {
            return Ok(None);
        };

        let attendees: Vec<Attendee> = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT name, email FROM meeting_attendees
                     WHERE meeting_id = ?1 ORDER BY identity",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![&id], |row| {
                    Ok(Attendee {
                        name: row.get(0)?,
                        email: row.get(1)?,
                    })
                })
                .map_err(storage_err)?;
            rows.collect::<Result<_, _>>().map_err(storage_err)?
        };

        let named_speakers: BTreeMap<String, String> = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT ms.label, s.name
                     FROM meeting_speakers ms
                     JOIN speakers s ON s.id = ms.speaker_id
                     WHERE ms.meeting_id = ?1 AND ms.match_state IN ('auto', 'confirmed')
                     ORDER BY ms.label",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![&id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                })
                .map_err(storage_err)?;
            let mut map = BTreeMap::new();
            for row in rows {
                let (label, name) = row.map_err(storage_err)?;
                map.insert(label, name);
            }
            map
        };

        let (raw_src, enhanced_src): (String, String) = conn
            .prepare_cached(
                "SELECT raw_notes, enhanced_notes FROM notes_fts WHERE meeting_id = ?1 LIMIT 1",
            )
            .map_err(storage_err)?
            .query_row(params![&id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()
            .map_err(storage_err)?
            .unwrap_or_default();

        let (raw_notes, raw_notes_truncated) = truncate_chars(&raw_src, NOTE_MAX_CHARS);
        let (enhanced_notes, enhanced_notes_truncated) = if enhanced_src.is_empty() {
            (None, false)
        } else {
            let (text, truncated) = truncate_chars(&enhanced_src, NOTE_MAX_CHARS);
            (Some(text), truncated)
        };

        let commitments: Vec<MeetingCommitmentOutput> = {
            let mut stmt = conn
                .prepare_cached(
                    "SELECT id, owner, text, status, due_hint, timestamp_ms, created_at
                     FROM commitments
                     WHERE meeting_id = ?1
                     ORDER BY created_at DESC, id DESC",
                )
                .map_err(storage_err)?;
            let rows = stmt
                .query_map(params![&id], |row| {
                    let timestamp_ms: Option<i64> = row.get(5)?;
                    Ok(MeetingCommitmentOutput {
                        id: row.get(0)?,
                        owner: row.get(1)?,
                        text: row.get(2)?,
                        status: row.get(3)?,
                        due_hint: row.get(4)?,
                        timestamp_ms,
                        at: timestamp_ms.map(format_timestamp_ms),
                        created_at: row.get(6)?,
                    })
                })
                .map_err(storage_err)?;
            rows.collect::<Result<_, _>>().map_err(storage_err)?
        };

        let (transcript, transcript_truncated, transcript_total_segments) = if include_transcript {
            let total_i64: i64 = conn
                .prepare_cached(
                    "SELECT COUNT(*) FROM transcript_segments
                     WHERE meeting_id = ?1 AND is_final = 1",
                )
                .map_err(storage_err)?
                .query_row(params![&id], |row| row.get(0))
                .map_err(storage_err)?;
            let total_segments = u64::try_from(total_i64.max(0)).unwrap_or(0);

            let mut stmt = conn
                .prepare_cached(
                    "SELECT speaker_label, start_ms, text
                     FROM transcript_segments
                     WHERE meeting_id = ?1 AND is_final = 1
                     ORDER BY start_ms ASC, rowid ASC
                     LIMIT ?2",
                )
                .map_err(storage_err)?;
            let fetch_limit = i64::try_from(TRANSCRIPT_MAX_SEGMENTS + 1).unwrap_or(2001);
            let rows = stmt
                .query_map(params![&id, fetch_limit], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                })
                .map_err(storage_err)?;

            let mut segments = Vec::new();
            let mut total_chars = 0usize;
            let mut truncated = false;

            for row in rows {
                let (speaker_label, start_ms, text) = row.map_err(storage_err)?;
                if segments.len() >= TRANSCRIPT_MAX_SEGMENTS {
                    truncated = true;
                    break;
                }
                let speaker = named_speakers
                    .get(&speaker_label)
                    .cloned()
                    .unwrap_or(speaker_label);
                let text_chars = text.chars().count();
                if total_chars + text_chars > TRANSCRIPT_MAX_CHARS {
                    if segments.is_empty() {
                        let (clipped, _) = truncate_chars(&text, TRANSCRIPT_MAX_CHARS);
                        segments.push(TranscriptSegmentOutput {
                            at: format_timestamp_ms(start_ms),
                            start_ms,
                            speaker,
                            text: clipped,
                        });
                    }
                    truncated = true;
                    break;
                }
                total_chars += text_chars;
                segments.push(TranscriptSegmentOutput {
                    at: format_timestamp_ms(start_ms),
                    start_ms,
                    speaker,
                    text,
                });
            }

            (Some(segments), Some(truncated), Some(total_segments))
        } else {
            (None, None, None)
        };

        Ok(Some(GetMeetingOutput {
            id,
            title,
            created_at,
            space,
            duration_sec: u32::try_from(duration_i64.max(0)).unwrap_or(0),
            status,
            local_only,
            has_audio,
            attendees,
            named_speakers,
            raw_notes,
            raw_notes_truncated,
            enhanced_notes,
            enhanced_notes_truncated,
            commitments,
            transcript,
            transcript_truncated,
            transcript_total_segments,
        }))
    });

    match result {
        Ok(Some(output)) => tool_json(&output),
        Ok(None) => tool_error(format!("Meeting not found: {meeting_id}")),
        Err(err) => tool_error(err.to_string()),
    }
}

// ----------------------------------------------------------- list_commitments

#[derive(Serialize)]
struct ListCommitmentsOutput {
    commitments: Vec<CommitmentItemOutput>,
}

#[derive(Serialize)]
struct CommitmentItemOutput {
    id: String,
    meeting_id: String,
    meeting_title: String,
    space: String,
    owner: Option<String>,
    text: String,
    status: String,
    due_hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    timestamp_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    at: Option<String>,
    created_at: String,
}

fn run_list_commitments(store: &Store, args: &JsonObject, allow_local: bool) -> CallToolResult {
    if let Err(msg) = reject_unknown_keys(args, &["status", "owner", "limit", "space"]) {
        return tool_error(msg);
    }
    let space = match parse_space(args) {
        Ok(space) => space,
        Err(msg) => return tool_error(msg),
    };

    let status_filter: Option<&str> = match args.get("status") {
        None => Some("open"),
        Some(val) => match val.as_str() {
            Some("open") => Some("open"),
            Some("done") => Some("done"),
            Some("all") => None,
            _ => {
                return tool_error(
                    "Argument 'status' must be one of: \"open\", \"done\", or \"all\".",
                );
            }
        },
    };

    let owner_pattern: Option<String> = match args.get("owner") {
        None => None,
        Some(val) => match val.as_str() {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    None
                } else {
                    Some(format!("%{}%", escape_like(&trimmed.to_lowercase())))
                }
            }
            None => return tool_error("Argument 'owner' must be a string."),
        },
    };

    let limit = match parse_limit(
        args,
        "limit",
        COMMITMENTS_LIMIT_DEFAULT,
        COMMITMENTS_LIMIT_MAX,
    ) {
        Ok(limit) => limit,
        Err(msg) => return tool_error(msg),
    };

    let result: AppResult<Vec<CommitmentItemOutput>> = store.with_conn(|conn| {
        let mut sql = String::from(
            "SELECT c.id, c.meeting_id, m.title, c.owner, c.text, c.status,
                    c.due_hint, c.timestamp_ms, c.created_at, m.space
             FROM commitments c
             JOIN meetings m ON m.id = c.meeting_id
             WHERE (? OR m.local_only = 0)",
        );
        let mut bind: Vec<SqlValue> = vec![SqlValue::Integer(i64::from(allow_local))];

        if let Some(status) = status_filter {
            sql.push_str(" AND c.status = ?");
            bind.push(SqlValue::Text(status.to_owned()));
        }
        if let Some(pattern) = owner_pattern {
            sql.push_str(" AND c.owner IS NOT NULL AND LOWER(c.owner) LIKE ? ESCAPE '\\'");
            bind.push(SqlValue::Text(pattern));
        }
        if let Some(spaces) = scope_json(conn, space.as_ref())? {
            sql.push_str(" AND m.space IN (SELECT value FROM json_each(?))");
            bind.push(SqlValue::Text(spaces));
        }

        sql.push_str(" ORDER BY c.created_at DESC, c.id DESC LIMIT ?");
        bind.push(SqlValue::Integer(i64::from(limit)));

        let mut stmt = conn.prepare(&sql).map_err(storage_err)?;
        let rows = stmt
            .query_map(params_from_iter(bind), |row| {
                let timestamp_ms: Option<i64> = row.get(7)?;
                Ok(CommitmentItemOutput {
                    id: row.get(0)?,
                    meeting_id: row.get(1)?,
                    meeting_title: row.get(2)?,
                    owner: row.get(3)?,
                    text: row.get(4)?,
                    status: row.get(5)?,
                    due_hint: row.get(6)?,
                    timestamp_ms,
                    at: timestamp_ms.map(format_timestamp_ms),
                    created_at: row.get(8)?,
                    space: row.get(9)?,
                })
            })
            .map_err(storage_err)?;

        rows.collect::<Result<_, _>>().map_err(storage_err)
    });

    match result {
        Ok(commitments) => tool_json(&ListCommitmentsOutput { commitments }),
        Err(err) => tool_error(err.to_string()),
    }
}

// -------------------------------------------------------------- list_speakers

#[derive(Serialize)]
struct ListSpeakersOutput {
    speakers: Vec<SpeakerItemOutput>,
}

#[derive(Serialize)]
struct SpeakerItemOutput {
    id: String,
    name: String,
    meeting_count: u32,
    latest_meeting_at: String,
}

fn run_list_speakers(store: &Store, args: &JsonObject, allow_local: bool) -> CallToolResult {
    if let Err(msg) = reject_unknown_keys(args, &["space"]) {
        return tool_error(msg);
    }
    let space = match parse_space(args) {
        Ok(space) => space,
        Err(msg) => return tool_error(msg),
    };

    let result: AppResult<Vec<SpeakerItemOutput>> = store.with_conn(|conn| {
        let spaces = scope_json(conn, space.as_ref())?;
        let mut stmt = conn
            .prepare_cached(
                "SELECT s.id, s.name, COUNT(DISTINCT m.id) AS meeting_count,
                        MAX(m.created_at) AS latest_meeting_at
                 FROM speakers s
                 JOIN meeting_speakers ms ON ms.speaker_id = s.id
                 JOIN meetings m ON m.id = ms.meeting_id
                 WHERE ms.match_state IN ('auto', 'confirmed')
                   AND (?1 OR m.local_only = 0)
                   AND (?2 IS NULL OR m.space IN (SELECT value FROM json_each(?2)))
                 GROUP BY s.id, s.name
                 ORDER BY latest_meeting_at DESC, s.name ASC",
            )
            .map_err(storage_err)?;
        let rows = stmt
            .query_map(params![allow_local, spaces], |row| {
                let count_i64: i64 = row.get(2)?;
                Ok(SpeakerItemOutput {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    meeting_count: u32::try_from(count_i64.max(0)).unwrap_or(0),
                    latest_meeting_at: row.get(3)?,
                })
            })
            .map_err(storage_err)?;
        rows.collect::<Result<_, _>>().map_err(storage_err)
    });

    match result {
        Ok(speakers) => tool_json(&ListSpeakersOutput { speakers }),
        Err(err) => tool_error(err.to_string()),
    }
}

// --------------------------------------------------------- get_upcoming_brief

#[derive(Serialize)]
struct UpcomingBriefOutput {
    fetched_at: Option<String>,
    stale: bool,
    window_hours: i64,
    events: Vec<BriefOutput>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

/// A [`MeetingBrief`] whose past meetings name their Space.
#[derive(Serialize)]
struct BriefOutput {
    event: CalendarEvent,
    past_meetings: Vec<PastMeetingOutput>,
    open_commitments: Vec<Commitment>,
}

#[derive(Serialize)]
struct PastMeetingOutput {
    #[serde(flatten)]
    meeting: PastMeeting,
    space: String,
}

fn with_spaces(store: &Store, brief: MeetingBrief) -> AppResult<BriefOutput> {
    let ids = brief.past_meetings.iter().map(|m| m.meeting_id.as_str());
    let mut spaces = spaces_of(store, ids)?;
    Ok(BriefOutput {
        event: brief.event,
        past_meetings: brief
            .past_meetings
            .into_iter()
            .filter_map(|meeting| {
                let space = spaces.remove(&meeting.meeting_id)?;
                Some(PastMeetingOutput { meeting, space })
            })
            .collect(),
        open_commitments: brief.open_commitments,
    })
}

fn run_get_upcoming_brief(
    store: &Store,
    args: &JsonObject,
    allow_local: bool,
    now: DateTime<Utc>,
) -> CallToolResult {
    if let Err(msg) = reject_unknown_keys(args, &["window_hours"]) {
        return tool_error(msg);
    }

    let window_hours = match args.get("window_hours") {
        None => BRIEF_WINDOW_DEFAULT_HOURS,
        Some(val) => match val.as_i64() {
            Some(hours) if (BRIEF_WINDOW_MIN_HOURS..=BRIEF_WINDOW_MAX_HOURS).contains(&hours) => {
                hours
            }
            _ => {
                return tool_error(format!(
                    "Argument 'window_hours' must be an integer between {BRIEF_WINDOW_MIN_HOURS} and {BRIEF_WINDOW_MAX_HOURS}."
                ));
            }
        },
    };

    let cache = match store.calendar_cache() {
        Ok(cache) => cache,
        Err(err) => return tool_error(err.to_string()),
    };

    let Some(cache) = cache else {
        return tool_json(&UpcomingBriefOutput {
            fetched_at: None,
            stale: false,
            window_hours,
            events: Vec::new(),
            note: Some(NO_CALENDAR_NOTE.to_owned()),
        });
    };

    let stale = DateTime::parse_from_rfc3339(&cache.fetched_at)
        .map(|dt| {
            now.signed_duration_since(dt.with_timezone(&Utc))
                > Duration::minutes(CALENDAR_STALE_MINUTES)
        })
        .unwrap_or(true);

    let window_end = now + Duration::hours(window_hours);
    let mut briefs = Vec::new();

    for event in &cache.events {
        let Ok(starts_at) = DateTime::parse_from_rfc3339(&event.starts_at) else {
            continue;
        };
        let Ok(ends_at) = DateTime::parse_from_rfc3339(&event.ends_at) else {
            continue;
        };
        let starts_utc = starts_at.with_timezone(&Utc);
        let ends_utc = ends_at.with_timezone(&Utc);
        if ends_utc > now && starts_utc <= window_end {
            match calendar::build_index_brief(store, event, allow_local)
                .and_then(|brief| with_spaces(store, brief))
            {
                Ok(brief) => briefs.push(brief),
                Err(err) => return tool_error(err.to_string()),
            }
        }
    }

    tool_json(&UpcomingBriefOutput {
        fetched_at: Some(cache.fetched_at),
        stale,
        window_hours,
        events: briefs,
        note: None,
    })
}
