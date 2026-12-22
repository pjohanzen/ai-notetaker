-- Schema v1. Applied once, inside a transaction; `PRAGMA user_version` records it.
-- The .md files in the vault are the source of truth for note text. This database
-- holds the transcript, anchors and settings, and indexes the notes for search.

CREATE TABLE meetings (
    id               TEXT PRIMARY KEY NOT NULL,
    title            TEXT NOT NULL,
    created_at       TEXT NOT NULL,              -- RFC 3339, UTC, so it sorts as text
    duration_sec     INTEGER NOT NULL DEFAULT 0,
    audio_path       TEXT,                       -- absolute; NULL once purged
    audio_expires_at TEXT,                       -- RFC 3339, UTC; NULL = nothing scheduled
    status           TEXT NOT NULL CHECK (status IN ('recording', 'processing', 'ready', 'failed')),
    vault_path       TEXT NOT NULL UNIQUE        -- absolute path of the meeting's .md file
) STRICT;

CREATE INDEX meetings_created_at ON meetings (created_at DESC);
CREATE INDEX meetings_audio_expiry ON meetings (audio_expires_at) WHERE audio_expires_at IS NOT NULL;

CREATE TABLE transcript_segments (
    rowid         INTEGER PRIMARY KEY,
    id            TEXT NOT NULL UNIQUE,
    meeting_id    TEXT NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    track         TEXT NOT NULL CHECK (track IN ('me', 'others')),
    speaker_label TEXT NOT NULL,
    start_ms      INTEGER NOT NULL,
    end_ms        INTEGER NOT NULL,
    text          TEXT NOT NULL,
    is_final      INTEGER NOT NULL CHECK (is_final IN (0, 1))
) STRICT;

CREATE INDEX transcript_segments_by_time ON transcript_segments (meeting_id, start_ms);

CREATE TABLE note_anchors (
    id           TEXT PRIMARY KEY NOT NULL,
    meeting_id   TEXT NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    line_index   INTEGER NOT NULL CHECK (line_index >= 0),
    timestamp_ms INTEGER NOT NULL CHECK (timestamp_ms >= 0),
    UNIQUE (meeting_id, line_index)
) STRICT;

-- Non-secret preferences only. API keys live in the macOS Keychain.
CREATE TABLE settings (
    key   TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) STRICT;

-- Transcript search: external-content index kept in step by the triggers below.
CREATE VIRTUAL TABLE transcript_fts USING fts5 (
    text,
    content = 'transcript_segments',
    content_rowid = 'rowid',
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER transcript_segments_ai AFTER INSERT ON transcript_segments BEGIN
    INSERT INTO transcript_fts (rowid, text) VALUES (new.rowid, new.text);
END;

CREATE TRIGGER transcript_segments_ad AFTER DELETE ON transcript_segments BEGIN
    INSERT INTO transcript_fts (transcript_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
END;

CREATE TRIGGER transcript_segments_au AFTER UPDATE OF text ON transcript_segments BEGIN
    INSERT INTO transcript_fts (transcript_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
    INSERT INTO transcript_fts (rowid, text) VALUES (new.rowid, new.text);
END;

-- Title and note search: one row per meeting, written by the storage module on save.
CREATE VIRTUAL TABLE notes_fts USING fts5 (
    meeting_id UNINDEXED,
    title,
    raw_notes,
    enhanced_notes,
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER meetings_ad AFTER DELETE ON meetings BEGIN
    DELETE FROM notes_fts WHERE meeting_id = old.id;
END;
