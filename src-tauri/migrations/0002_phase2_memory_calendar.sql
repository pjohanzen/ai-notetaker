-- Schema v2: cross-meeting memory, commitments, speakers and calendar links.
-- Only adds tables, so a Phase 1 database upgrades without touching existing rows.

-- ------------------------------------------------------------------ memory

CREATE TABLE meeting_chunks (
    rowid           INTEGER PRIMARY KEY,
    id              TEXT NOT NULL UNIQUE,
    meeting_id      TEXT NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    source          TEXT NOT NULL CHECK (source IN ('transcript', 'notes', 'enhanced')),
    ordinal         INTEGER NOT NULL,
    start_ms        INTEGER,                     -- NULL for a note with no known time
    end_ms          INTEGER,
    text            TEXT NOT NULL,
    content_hash    TEXT NOT NULL,               -- unchanged chunks keep their embedding
    embedding       BLOB,                        -- unit-length f32, little-endian
    embedding_model TEXT,                        -- vectors from different models never mix
    UNIQUE (meeting_id, source, ordinal),
    CHECK ((embedding IS NULL) = (embedding_model IS NULL))
) STRICT;

CREATE INDEX meeting_chunks_unembedded ON meeting_chunks (rowid) WHERE embedding IS NULL;

CREATE VIRTUAL TABLE chunks_fts USING fts5 (
    text,
    content = 'meeting_chunks',
    content_rowid = 'rowid',
    tokenize = 'unicode61 remove_diacritics 2'
);

CREATE TRIGGER meeting_chunks_ai AFTER INSERT ON meeting_chunks BEGIN
    INSERT INTO chunks_fts (rowid, text) VALUES (new.rowid, new.text);
END;

CREATE TRIGGER meeting_chunks_ad AFTER DELETE ON meeting_chunks BEGIN
    INSERT INTO chunks_fts (chunks_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
END;

CREATE TRIGGER meeting_chunks_au AFTER UPDATE OF text ON meeting_chunks BEGIN
    INSERT INTO chunks_fts (chunks_fts, rowid, text) VALUES ('delete', old.rowid, old.text);
    INSERT INTO chunks_fts (rowid, text) VALUES (new.rowid, new.text);
END;

CREATE TABLE commitments (
    id           TEXT PRIMARY KEY NOT NULL,
    meeting_id   TEXT NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    owner        TEXT,                           -- NULL when nobody was named
    text         TEXT NOT NULL,
    status       TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'done')),
    due_hint     TEXT,                           -- as spoken: "by Friday"
    timestamp_ms INTEGER,
    created_at   TEXT NOT NULL,
    -- 1 once a person adds, edits or checks it. Enhancing again never touches those.
    user_owned   INTEGER NOT NULL DEFAULT 0 CHECK (user_owned IN (0, 1))
) STRICT;

CREATE INDEX commitments_by_status ON commitments (status, created_at DESC);
CREATE INDEX commitments_by_meeting ON commitments (meeting_id);

-- ---------------------------------------------------------------- speakers

CREATE TABLE speakers (
    id         TEXT PRIMARY KEY NOT NULL,
    name       TEXT NOT NULL,                    -- not unique: two people can be "Sarah"
    created_at TEXT NOT NULL
) STRICT;

-- Biometric data. Created only when a person names a speaker, never sent anywhere, and
-- deleted with the speaker.
CREATE TABLE speaker_voiceprints (
    id              TEXT PRIMARY KEY NOT NULL,
    speaker_id      TEXT NOT NULL REFERENCES speakers (id) ON DELETE CASCADE,
    meeting_id      TEXT REFERENCES meetings (id) ON DELETE SET NULL,
    embedding       BLOB NOT NULL,               -- unit-length f32, little-endian
    embedding_model TEXT NOT NULL,
    speech_ms       INTEGER NOT NULL,
    created_at      TEXT NOT NULL
) STRICT;

CREATE INDEX speaker_voiceprints_by_speaker ON speaker_voiceprints (speaker_id);

-- One row per voice in a meeting, keyed by the transcript's speaker_label.
CREATE TABLE meeting_speakers (
    meeting_id      TEXT NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    label           TEXT NOT NULL,
    speaker_id      TEXT REFERENCES speakers (id) ON DELETE SET NULL,
    match_state     TEXT NOT NULL CHECK (match_state IN
                        ('unknown', 'suggested', 'auto', 'confirmed', 'dismissed')),
    score           REAL,
    -- Kept so a speaker can still be named after the recording is purged.
    embedding       BLOB,
    embedding_model TEXT,
    speech_ms       INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (meeting_id, label)
) STRICT;

CREATE INDEX meeting_speakers_by_speaker ON meeting_speakers (speaker_id);

-- ---------------------------------------------------------------- calendar

CREATE TABLE meeting_attendees (
    meeting_id TEXT NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    -- Lowercased email, or the lowercased name when the invitation has no email.
    identity   TEXT NOT NULL,
    name       TEXT,
    email      TEXT,
    PRIMARY KEY (meeting_id, identity)
) STRICT;

CREATE INDEX meeting_attendees_by_identity ON meeting_attendees (identity);

CREATE TABLE meeting_events (
    meeting_id TEXT PRIMARY KEY NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    event_id   TEXT NOT NULL,                    -- one occurrence
    series_id  TEXT,                             -- shared by every occurrence
    starts_at  TEXT NOT NULL
) STRICT;

CREATE INDEX meeting_events_by_series ON meeting_events (series_id);
