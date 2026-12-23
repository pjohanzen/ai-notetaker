# W2 vault-watcher: take in meeting files changed by other apps

Read `docs/swarm/COMMON.md` first, then `docs/swarm/phase3.5/PLAN.md` ("Watcher rules" and the
Stage 0b table), `docs/ARCHITECTURE.md` ("Phase 3.5 decisions", "Vault file format"), and the
stubs you fill in.

## Scope

You own `src-tauri/src/watcher/` and `src-tauri/src/storage/vault_sync.rs`, and nothing else.
Add files under `watcher/` freely, and `Store` methods and private helpers in `vault_sync.rs`.
Keep every public signature already in `watcher/mod.rs` and `vault_sync.rs` exactly as it is.

Read-only, and what you use from them:
- `src-tauri/src/storage/vault.rs`: `read_doc(path) -> VaultDoc` with `frontmatter`,
  `raw_notes`, `enhanced_notes`, `has_frontmatter`, `has_raw_markers()`, `has_enhanced_markers()`,
  `frontmatter_str(key)`. Every write already calls `crate::watcher::note_self_write(path, bytes)`
  before the file appears at `path`: in `create_meeting_file` before `create_new`, and in
  `write_atomic` before the rename. The `#[allow(dead_code)]` there goes at the merge; leave it.
- `src-tauri/src/storage/{mod,db,search}.rs`: `Store` (its `lock_conn()` is private to `storage`,
  so `vault_sync.rs` may use it; it is not reentrant), `db::get_meeting`,
  `db::update_meeting_metadata`, `search::upsert_notes_fts`, `db::storage_err`.
- `src-tauri/src/contracts.rs`: `VaultMeetingUpdated`, `VaultChange`, `Meeting`,
  `VAULT_DEBOUNCE_MS`, `VAULT_DEBOUNCE_MAX_MS`, `SELF_WRITE_TTL_MS`.
- `src-tauri/src/lib.rs` (`vault_update_handler`) and `src-tauri/src/commands.rs`
  (`apply_runtime_settings`) show how you are called: one `VaultWatch` is managed; `retarget`
  runs on a blocking thread at startup and after each settings save; `stop` on quit. The callback
  emits `vault-meeting-updated` and calls `insights::notes_edited_outside`, which never embeds for
  a Local-Only meeting. You never call `insights`, `memory` or anything that embeds.

## The self-write registry (`watcher/`)

- Process-wide (`std::sync::LazyLock<Mutex<...>>`): `storage/vault.rs` has no handle to pass, and
  tests call it too.
- Key: the canonical path, made as `canonicalize(parent).join(file_name)` because the file may not
  exist yet (`/var` vs `/private/var`, symlinked folders). If the parent cannot be canonicalized,
  use the path as given.
- Value: every hash written there in the last `SELF_WRITE_TTL_MS`, with its time. A list, not one
  slot: the app often writes a file twice within a second (create, then status). Prune old entries
  on every insert and lookup.
- A file is ours when the hash of the bytes now on disk is in the list.

## The watcher (`watcher/`)

- `notify` 8.2.2 `RecommendedWatcher` (FSEvents), `RecursiveMode::NonRecursive` on the vault
  folder. Its event handler only sends on an unbounded `std::sync::mpsc` channel: never a lock,
  never a bounded send. `FsEventWatcher::stop` spins until its run loop is idle, so a blocking
  handler deadlocks quit (see `notify-8.2.2/src/fsevent.rs`).
- One named thread drains the channel into a pure debounce (`VAULT_DEBOUNCE_MS` quiet,
  `VAULT_DEBOUNCE_MAX_MS` at most from the first event of a path) and sleeps with
  `recv_timeout` until the next deadline. No polling.
- Paths considered: extension `.md` (any case), file name not starting with `.` (the app's temp
  files are `.<name>.<uuid>.tmp`), directly in the vault folder, and not a symlink
  (`symlink_metadata`).
- A due batch: read each existing file's bytes once; skip ours; then call
  `store.sync_vault_file(path)` for existing files first and `store.vault_file_missing(path)` for
  gone ones, so a rename is seen as a move before its old path is reported missing. Each
  `Some(update)` goes to the callback.
- An FSEvents rescan flag (`event.need_rescan()`), start and retarget all reconcile: every meeting
  whose file is in this folder is synced; when some of them are gone, the folder's unknown `.md`
  files are read for their frontmatter `id` to find moves. Reconcile reports `Modified` and
  `Moved`, never `Missing`.
- Stop: drop the notify watcher first, then end the thread (close the channel or send a stop
  message) and join it with a bound of about 2 s; past it, log and let it go. No callback after
  `stop` returns. `retarget` already stops the old one before starting the new one.

## Taking in a file (`storage/vault_sync.rs`)

- Read and parse the file before taking the Store lock: iCloud or Dropbox files can be slow, and
  the lock blocks every command.
- Leave the index alone (return `None`) when the file is empty or only whitespace, lacks complete
  frontmatter (`!has_frontmatter`), lacks raw markers, lost its enhanced markers while `notes_fts`
  holds enhanced notes for it, or will not parse.
- Find the meeting by frontmatter `id` (when that row exists), else by `vault_path`. Compare paths
  canonically.
  - The id's row points at another path that still exists: this file is a copy. Ignore it.
  - The id's row points at a path that is gone, and this file's parent is the vault folder: a
    move. Update `vault_path` and report `Moved`.
  - Two files claiming one id: the one at the row's `vault_path` wins.
- Take only the title and the two note sections. Title: trimmed, newlines collapsed to spaces,
  ignored when blank. Never read `status`, `duration_sec`, `audio_path`, `audio_expires_at` or any
  other key from the file.
- Compare with the row and its `notes_fts` entry. Nothing changed and no move: `None`. Otherwise
  update `meetings` and `notes_fts` in one transaction and return the flags and the stored meeting.
  Never write the file. Never delete a row.
- `vault_file_missing`: the meeting whose `vault_path` is this file, as `Missing`, unchanged.

## Tests (required)

With a real `Store` on a temporary database and a temporary vault (see `storage/tests.rs`'s
`TestEnv` for the pattern; never the real app folder):
1. An outside edit of the raw notes is taken in: `raw_changed`, `notes_fts` updated, `search`
   finds the new word.
2. An outside title edit in the frontmatter updates the title in `meetings` and `notes_fts`.
3. Our own writes are ours: after `save_raw_notes` and `save_enhanced_notes` (two writes in quick
   succession), the file on disk is recognised by the registry. A write that only changes metadata
   (`set_status`) is not recorded, since it can carry an outside edit the index does not have yet:
   the watcher compares it with the index and finds nothing (changed in `915bd13`).
4. Malformed YAML, unclosed frontmatter, stripped markers, stripped enhanced markers with enhanced
   notes indexed, an empty file: `None`, and the index exactly as before.
5. `status`, `duration_sec` and `audio_path` changed in the file: the row is unchanged.
6. A rename inside the vault is `Moved` with the new `vault_path`; a copy is ignored; a symlink is
   skipped; a file in a subfolder is skipped.
7. A deleted file is `Missing` and the row, transcript and FTS entry remain.
8. A Local-Only meeting's update carries `meeting.local_only == true` (the caller decides on
   embedding from it), and nothing in `watcher/` or `vault_sync.rs` calls `memory` or `insights`.
9. The debounce: quiet window, maximum wait, several paths, no event lost.
10. A live FSEvents test: start a `VaultWatcher` on a temporary vault, rewrite a meeting file from
    the test as another app would (write a temp file, rename it over), and receive one `Modified`
    within 5 s; a write through the `Store` yields none within 2 s; after `stop`, no callback.
11. Retarget to another folder and back; stop returns within the bound.

## Checks

In your worktree: `source scripts/env.sh`, `export CARGO_BUILD_JOBS=2`, then in `src-tauri`:
`cargo fmt --check`, `cargo clippy --all-targets` (no warnings), `cargo test`. Then report as
`docs/swarm/COMMON.md` says, including timing seen in the live FSEvents test.
