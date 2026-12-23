-- Phase 3: recipes, outbound webhooks, the live co-pilot, commitment tombstones, and the
-- calendar cache the MCP server reads instead of EventKit.
--
-- New settings (mcp_allow_local_only, voice_strictness, copilot_enabled) live in the
-- existing key/value `settings` table and need no schema change.

-- Custom recipes. The four built-in recipes are defined in code and are never stored, so
-- they cannot be edited or deleted.
CREATE TABLE recipes (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL CHECK (length(trim(name)) > 0),
    instructions  TEXT NOT NULL CHECK (length(trim(instructions)) > 0),
    output_format TEXT NOT NULL CHECK (output_format IN ('markdown', 'plain_text', 'json')),
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);

-- Each run keeps its own copy of the recipe name and format, so editing or deleting a
-- recipe never changes an output already saved. Runs never touch the notes.
CREATE TABLE recipe_runs (
    id            TEXT PRIMARY KEY,
    meeting_id    TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
    recipe_id     TEXT NOT NULL,
    recipe_name   TEXT NOT NULL,
    output_format TEXT NOT NULL CHECK (output_format IN ('markdown', 'plain_text', 'json')),
    output        TEXT NOT NULL,
    llm_provider  TEXT NOT NULL,
    llm_model     TEXT NOT NULL,
    created_at    TEXT NOT NULL
);
CREATE INDEX recipe_runs_by_meeting ON recipe_runs(meeting_id, created_at DESC);

-- The signing secret and every header value live in the macOS Keychain. This table holds
-- only the Keychain account name of the secret and the names of the headers.
CREATE TABLE webhooks (
    id                 TEXT PRIMARY KEY,
    name               TEXT NOT NULL CHECK (length(trim(name)) > 0),
    url                TEXT NOT NULL,
    enabled            INTEGER NOT NULL DEFAULT 1 CHECK (enabled IN (0, 1)),
    signing_secret_ref TEXT NOT NULL,
    headers_json       TEXT NOT NULL DEFAULT '[]',
    event_types        TEXT NOT NULL DEFAULT '[]',
    created_at         TEXT NOT NULL,
    updated_at         TEXT NOT NULL
);

-- No payload is stored: a retry rebuilds it from the meeting as it is now, so a deleted
-- meeting can never be sent again.
CREATE TABLE webhook_deliveries (
    id              TEXT PRIMARY KEY,
    webhook_id      TEXT NOT NULL REFERENCES webhooks(id) ON DELETE CASCADE,
    meeting_id      TEXT REFERENCES meetings(id) ON DELETE SET NULL,
    recipe_run_id   TEXT REFERENCES recipe_runs(id) ON DELETE SET NULL,
    event_type      TEXT NOT NULL,
    trigger_kind    TEXT NOT NULL CHECK (trigger_kind IN ('automatic', 'manual')),
    status          TEXT NOT NULL CHECK (status IN ('pending', 'delivered', 'failed', 'blocked')),
    attempts        INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    response_status INTEGER,
    error           TEXT,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL
);
CREATE INDEX webhook_deliveries_by_webhook ON webhook_deliveries(webhook_id, created_at DESC);
CREATE INDEX webhook_deliveries_by_time ON webhook_deliveries(created_at DESC);

-- Agenda items belong to a meeting, or to a calendar event before its meeting starts.
-- Starting the meeting moves the event's items to it.
CREATE TABLE agenda_items (
    id            TEXT PRIMARY KEY,
    meeting_id    TEXT REFERENCES meetings(id) ON DELETE CASCADE,
    event_id      TEXT,
    position      INTEGER NOT NULL,
    text          TEXT NOT NULL CHECK (length(trim(text)) > 0),
    checked       INTEGER NOT NULL DEFAULT 0 CHECK (checked IN (0, 1)),
    checked_at_ms INTEGER CHECK (checked_at_ms IS NULL OR checked_at_ms >= 0),
    source        TEXT NOT NULL CHECK (source IN ('calendar', 'user')),
    created_at    TEXT NOT NULL,
    CHECK ((meeting_id IS NULL) <> (event_id IS NULL))
);
CREATE INDEX agenda_items_by_meeting ON agenda_items(meeting_id, position);
CREATE INDEX agenda_items_by_event ON agenda_items(event_id, position);

-- Decision and action markers set during a recording. An action marker owns the open
-- commitment it created; deleting the marker deletes that commitment too.
CREATE TABLE meeting_markers (
    id            TEXT PRIMARY KEY,
    meeting_id    TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
    kind          TEXT NOT NULL CHECK (kind IN ('decision', 'action')),
    timestamp_ms  INTEGER NOT NULL CHECK (timestamp_ms >= 0),
    text          TEXT NOT NULL CHECK (length(trim(text)) > 0),
    commitment_id TEXT REFERENCES commitments(id) ON DELETE SET NULL,
    created_at    TEXT NOT NULL
);
CREATE INDEX meeting_markers_by_meeting ON meeting_markers(meeting_id, timestamp_ms);

-- A commitment someone deleted, or rewrote, by its normalized text. Extraction skips these,
-- so enhancing the notes again never brings a deleted commitment back.
CREATE TABLE commitment_tombstones (
    meeting_id TEXT NOT NULL REFERENCES meetings(id) ON DELETE CASCADE,
    text_key   TEXT NOT NULL,
    created_at TEXT NOT NULL,
    PRIMARY KEY (meeting_id, text_key)
) WITHOUT ROWID;

-- The next day of calendar events as the app last read them, without event notes. Written
-- by the app on every calendar refresh and cleared when calendar access is lost. The MCP
-- server reads it so that it never asks EventKit itself.
CREATE TABLE calendar_cache (
    id          INTEGER PRIMARY KEY CHECK (id = 1),
    events_json TEXT NOT NULL,
    fetched_at  TEXT NOT NULL
);
