# W4 the Audio Inbox

Read `docs/swarm/COMMON.md` first, then `docs/swarm/phase4/PLAN.md` ("Part 4" and the "Stage 0b"
table, rows 8, 9, 10), `docs/ARCHITECTURE.md` ("Phase 4 decisions"), and the stubs.

## Scope

You own `src-tauri/src/inbox/` (add files freely) and `src-tauri/src/storage/inbox_repo.rs`. Everything
else is read-only. Look at `src-tauri/src/watcher/` for how this codebase uses `notify` and stops it
(its comments on locks and `FsEventWatcher::stop` apply to you), and at `storage/tests.rs` for a test
environment.

Use: `importer::{is_importable, run, OpenedStt, OnStage}`, `commands::import_into` (runs an import into an
existing meeting, reports progress and starts what follows), `SttEngine::from_settings(..).open_with(hints)`,
`Store::{create_meeting_in, stt_hints, settings, set_status, meeting}`, `AppState::recording_path`, and
from `contracts.rs` the inbox constants, `InboxStatus`, `InboxState`, `InboxImport`, `InboxAfterImport`,
`event::{INBOX_STATUS, MEETING_ADDED}`.

## What it does

A user points it at a folder, for example one their iPhone's Voice Memos are shared to. New `.m4a`,
`.mp3`, `.wav` and `.mp4` files there become meetings by themselves.

- **Off by default.** `apply_settings(app, before, settings)` starts, stops or retargets it, returns at
  once, and never blocks or fails a save. Unchanged inbox settings restart nothing. Changing only the
  target Space, Local-Only or what happens afterwards applies to the next file.
- **What was there stays there.** When a save turns the inbox on, or points it elsewhere (`before` is
  `Some`), the files already in the folder are recorded in `inbox_files` without a hash and left
  alone. Their number is `InboxStatus.existing`, and `import_existing_inbox_files` queues them. At
  app start (`before` is `None`) files that are not in `inbox_files` are new and are imported: they
  arrived while the app was closed.
- **Which files.** Directly in the folder, not in subfolders; `is_importable`; not hidden, not a
  symlink, a regular file, not empty, and not only in iCloud (`SF_DATALESS` in `st_flags`, from
  `symlink_metadata`, before anything opens the file). An online-only file is not an error: it waits
  until the system has it.
- **When a file is ready.** Size and modification time unchanged for `INBOX_STABLE_MS`, and the same before
  and after hashing. A copy in progress, a sync client that writes in bursts, and a temporary name
  renamed at the end must each give exactly one import of the complete file.
- **Never twice.** SHA-256 (`aws-lc-rs`, as elsewhere) read in chunks. The hash is the key in
  `inbox_imports`: `imported` and `failed` are final, whatever the file's name or folder. An unchanged
  file (`inbox_files`: same name, size and time) is not even read again. Deleting the meeting does not
  bring the file back. A file whose bytes change is a new file.
- **One at a time, and never during a recording**: Whisper is shared, and the recording comes first.
  `recording_changed` tells you to look again at `state.session`. An import already running when a recording
  starts may finish.
- **Engine.** Settings as they are, but Local-Only when `inbox_local_only` is on: then
  `NewMeeting.local_only` is true and the engine is built from settings with
  `privacy_mode = LocalOnly`. A Local-Only import must never reach the cloud provider: make that hard to
  get wrong, and test it. No key or no model (`open_with` fails with `MissingApiKey` or
  `ModelMissing`): create nothing, state `Waiting` with that message, and look again after a save of
  Settings, a model download (retry every minute while waiting is fine) or a new file.
- **An import.** Insert the `importing` row and create the meeting (title: the file's stem) in
  `inbox_space`, `audio_layout: Mixed`, status `Processing`; emit `meeting-added`; then
  `commands::import_into`. Success: `imported`. Then `InboxAfterImport::MoveToImported` moves the
  file to `Imported/` under a free name with `rename` (reserve it with `create_new`, never
  overwrite); if that fails the import still counts, and the problem is in `error`.
  A failure that is about the file (macOS cannot read it) is `failed` and final; its empty meeting is
  removed again and `error` says why. When the audio was converted but transcription failed, keep
  the meeting, marked failed with its audio (`importer` does that), and record it as `imported`: the user
  can transcribe it again. A network error must not lose the file or loop: decide, and say how.
- **Cut off.** A row still `importing` at start belongs to an import that was interrupted: continue into the same
  meeting if it exists (set it to `Processing` first: startup marked it failed), else start again.
  If the source file is gone but the audio was converted, finish from that.
- **The folder goes away**: state `FolderMissing`, look again every `INBOX_RETRY_MS`, and carry on when it is
  back, taking files that came meanwhile as new.
- **Never** delete, change or overwrite a file of the user. The only write in the folder is
  creating `Imported/` and renaming into it. Check at run time too, not only when settings are
  saved, that the folder is not the vault, inside it, or the app's audio folder (symlinks resolved).
- `InboxStatus` goes out as `inbox-status` when it changes, and only then. File names only, no paths, and none of
  this in logs beyond a short reason.
- `shutdown` returns within a second, even during an import, hashing or a wait. The next start continues.

## Shape

Separate deciding from doing, so the rules are tested without Tauri, FSEvents or time: a pure queue
or state machine with the time passed in; a small trait for what it needs from the app (is something
recording, open an engine, run an import), with the real one built from `AppHandle`. One worker
thread or task sleeps until the next event or deadline; no polling while there is nothing to wait for.
Hashing happens off the async threads.

## Tests (required)

Readiness: a slow copy in parts, a rename at the end, an empty file, `.icloud` and hidden names, a
symlink, a file deleted while waiting. Dedup: same bytes under another name, renamed, after a restart, after
the meeting was deleted, two identical files at once. The files already there: counted, not imported, then
imported on request. Recording holds the queue. Missing key waits and later succeeds. Corrupt audio is
final and leaves no meeting. Local-Only never opens a cloud engine, with a fake that fails the test
if it does. Resume after a cut-off at each step. Move to `Imported/` with a name taken. The folder removed
and back, with real FSEvents in a temporary folder. The original's bytes are the same at the end of every
test. Use generated WAV audio (see `importer.rs` tests); one test runs a real conversion.

## Checks

`cargo fmt --check`, `cargo clippy --all-targets` (no warnings), `cargo test`, all in `src-tauri`
with `CARGO_BUILD_JOBS=2`. Then report as `COMMON.md` says, including what needs a real iPhone or iCloud.
