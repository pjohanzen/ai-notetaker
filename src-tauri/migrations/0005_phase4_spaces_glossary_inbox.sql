-- Phase 4: Spaces (vault subfolders), the glossary, who wrote which enhanced line, and the
-- Audio Inbox. Other new settings live in the key/value `settings` table.

-- The folder of the meeting's file, relative to the vault: "Clients/Acme", or '' for the vault
-- folder itself. Until now every file was in the vault folder itself. Never an absolute path, so
-- the MCP server can read and return it.
ALTER TABLE meetings ADD COLUMN space TEXT NOT NULL DEFAULT '';
CREATE INDEX meetings_by_space ON meetings (space, created_at DESC);

-- What the audio file holds: 'me_others' for a recording (left is Me, right is Others), 'mixed'
-- for an import. Only recordings have a transcript of Me, a linked event or a marker.
ALTER TABLE meetings ADD COLUMN audio_layout TEXT NOT NULL DEFAULT 'mixed'
    CHECK (audio_layout IN ('mixed', 'me_others'));
UPDATE meetings SET audio_layout = 'me_others'
WHERE EXISTS (SELECT 1 FROM transcript_segments s
              WHERE s.meeting_id = meetings.id AND s.track = 'me')
   OR EXISTS (SELECT 1 FROM meeting_events e WHERE e.meeting_id = meetings.id)
   OR EXISTS (SELECT 1 FROM meeting_markers k WHERE k.meeting_id = meetings.id);

-- What a person set for a Space. The folders in the vault are the truth about which exist.
CREATE TABLE spaces (
    path              TEXT PRIMARY KEY NOT NULL COLLATE NOCASE CHECK (length(path) > 0),
    default_recipe_id TEXT,
    created_at        TEXT NOT NULL
) STRICT;

-- Names, products and acronyms speech recognition should know. `hint` says what a term means
-- and goes only to language models.
CREATE TABLE glossary_terms (
    id         TEXT PRIMARY KEY NOT NULL,
    term       TEXT NOT NULL CHECK (length(trim(term)) > 0),
    hint       TEXT,
    created_at TEXT NOT NULL
) STRICT;
CREATE UNIQUE INDEX glossary_terms_by_text ON glossary_terms (term COLLATE NOCASE);

-- Which lines of the enhanced notes keep the user's own words, as a JSON array of
-- [normalized line, which occurrence of it]. Beside the notes, so the .md file stays plain
-- Markdown. No row: not known.
CREATE TABLE enhanced_provenance (
    meeting_id      TEXT PRIMARY KEY NOT NULL REFERENCES meetings (id) ON DELETE CASCADE,
    user_lines_json TEXT NOT NULL
) STRICT;

-- Every file the Audio Inbox has taken in, by the SHA-256 of its bytes. A row outlives its
-- meeting, so a file that is synced again never brings a deleted meeting back.
CREATE TABLE inbox_imports (
    content_hash TEXT PRIMARY KEY NOT NULL CHECK (length(content_hash) = 64),
    file_name    TEXT NOT NULL,                  -- the name only, never a path
    byte_size    INTEGER NOT NULL CHECK (byte_size >= 0),
    meeting_id   TEXT REFERENCES meetings (id) ON DELETE SET NULL,
    status       TEXT NOT NULL CHECK (status IN ('importing', 'imported', 'failed')),
    error        TEXT,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL
) STRICT;
CREATE INDEX inbox_imports_by_time ON inbox_imports (created_at DESC);
CREATE INDEX inbox_imports_by_meeting ON inbox_imports (meeting_id) WHERE meeting_id IS NOT NULL;

-- Files the inbox has already looked at, so the same file is not read again at every start.
-- `content_hash` is NULL for a file that was there before the inbox was turned on: it is only
-- imported when the user asks.
CREATE TABLE inbox_files (
    folder       TEXT NOT NULL,
    file_name    TEXT NOT NULL,
    byte_size    INTEGER NOT NULL,
    modified_ms  INTEGER NOT NULL,
    content_hash TEXT,
    PRIMARY KEY (folder, file_name)
) STRICT;

-- Without a language, Deepgram transcribes English and Whisper detects the language. An app that
-- was already set up for the cloud keeps English; Local-Only and new installs start with
-- Auto-detect.
INSERT INTO settings (key, value)
SELECT 'stt_language', 'en'
WHERE EXISTS (SELECT 1 FROM settings WHERE key = 'vault_path')
  AND NOT EXISTS (SELECT 1 FROM settings WHERE key = 'privacy_mode' AND value = 'local_only');
