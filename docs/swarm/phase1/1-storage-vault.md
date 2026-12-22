# Worker 1: storage-vault

**You own:** `src-tauri/src/storage/` (split it into files as you see fit).

Implement every method of `Store` as documented on its signature.

**Database**
- Apply `migrations/0001_init.sql` with `include_str!` in one transaction, tracked by
  `PRAGMA user_version`. Opening twice is a no-op. A database newer than the app is an
  error, not a downgrade.
- One connection behind a `Mutex`. WAL, `foreign_keys = ON`, a busy timeout, and a small
  page cache (about 2 MB). Use `prepare_cached` for hot statements. Recover from a
  poisoned lock rather than panicking.
- SQLite is the macOS system library. Do not enable `bundled`.
- Settings are stored as key/value rows. Unknown or missing keys fall back to defaults.
  Never store an API key.

**Vault files** (format in `docs/ARCHITECTURE.md`)
- Name files `YYYY-MM-DD HHmm Title.md` in local time, sanitised for macOS and other
  filesystems, with a numeric suffix on collision. Never overwrite an existing file.
- Write atomically: temporary file in the same folder, then rename.
- Preserve unknown frontmatter keys and any text outside the markers. If a person removed
  the markers, never lose their text: treat the body as raw notes and restore the markers
  on the next save.
- Note text containing the marker strings themselves must round-trip.
- `duration_sec`, `audio_path`, `audio_expires_at`, `status` and `title` in the file stay in
  step with the database.
- When a meeting's file is missing, return an error that names the path. Do not silently
  recreate it empty. `delete_meeting` still works.
- Changing the vault folder affects new meetings only. Existing ones keep their path.

**Search**
- `transcript_fts` is maintained by triggers; you maintain `notes_fts` on every write, and
  refresh it when `meeting()` finds the file changed on disk.
- Turn user input into quoted prefix terms so no input can be an FTS5 syntax error.
- Build snippets with FTS5 `snippet()` using U+E000 and U+E001 as match markers. Rank title
  hits first, then by relevance, with at most a few hits per meeting.

**Retention**
- Expiry is the finish time plus 7, 14 or 30 days. `AfterEnhancement` schedules none.
- Only delete a file that resolves to a path inside the audio directory; refuse symlinks
  and `..`. A recording that is already gone counts as purged.
- Use `NSFileManager` `trashItemAtURL` for the `.md` file on delete.

**Tests:** migration fresh and repeated; settings round-trip and defaults; frontmatter and
Markdown round-trip including Unicode, colons and quotes in titles, a notes body containing
`---`, headings and marker strings; preserved unknown keys and outside text; raw save
leaves enhanced untouched and the reverse; anchors replaced together; missing file; search
across title, notes and transcript, hostile input (`"`, `*`, `AND`, `(`, emoji), and
removal from the index on delete; expiry for each retention setting; purge boundary at
exactly `now`; purge refusing a path outside the audio directory; `recover_interrupted`.
Use `tempfile` folders only. Tests must not put anything in the real Trash: keep that call
behind a small seam.

**Checks:** `cargo test storage`, `cargo clippy --all-targets`, `cargo fmt --check`.
