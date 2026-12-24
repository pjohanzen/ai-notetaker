# Phase 4 plan: 1.0 call reliability, vault Spaces and the Audio Inbox

Base: `main` at `c45e875` (Phase 3.5 complete). Status labels: COMPLETED, PLANNED, WAITING ON
EXTERNAL PARTY, FUTURE / OPTIONAL.

1. Close the four known limits of Phase 3.5: text typed just before quitting, a half-written
   export, 24-hour times in the menu bar, and a vault folder that goes away.
2. Calls: a glossary, a speaker-bleed gate, a language setting, and transcribing a recording again.
3. Spaces (vault subfolders), Join & Record, a disclosure notice, and who wrote which line of the
   enhanced notes.
4. An Audio Inbox: a folder whose new audio files become meetings.

Budgets: `.app` under 12 MiB (now 9.60), JavaScript at startup under 115 kB gzip (now 100.03),
idle app memory 25 to 40 MB (now 27). No `features = ["full"]`, no Accessibility permission, no
FFmpeg, no bundled weights, system SQLite, no new npm package, and no new crate unless Opus agrees.

## Wave 0, landed by Opus before the workers start

- Migration `0005_phase4_spaces_glossary_inbox.sql`, `contracts.rs`, `src/types/ipc.ts`, settings
  storage, `privacy.rs`, stubs for every new command, all wiring in `lib.rs`, `commands.rs`,
  `session.rs`.
- `storage/spaces.rs`, the path rules: `SpacePath` parsing and `resolve_space_dir`. One copy of the
  security rules, used by the watcher, the vault, the inbox and MCP.
- `importer.rs`: the import pipeline taken out of the `import_audio` command, so the inbox and the
  command run the same code.

## Migration 0005

| Change | Why |
|---|---|
| `meetings.space TEXT NOT NULL DEFAULT ''` + index | The folder of the meeting file relative to the vault, `/` between parts, `''` for the vault folder itself. Kept in SQLite so that MCP and Ask Memory filter in SQL and never see a host path. Until now every meeting file sat in the vault folder itself, so `''` is right for old rows |
| `meetings.audio_layout` (`mixed`, `me_others`), default `mixed` | A recording holds Me on the left and Others on the right; an import does not. Transcribing again needs to know. Old rows become `me_others` when they have a `me` segment, a linked event or a marker: only recordings have those |
| `spaces (path, default_recipe_id, created_at)`, unique without case | Settings of a Space only. The folders on disk are the truth |
| `glossary_terms (id, term, hint, created_at)`, unique without case | |
| `inbox_files (folder, file_name, byte_size, modified_ms, content_hash)` | Files already looked at, so nothing is hashed again at every start. No hash: the file was there before the inbox was turned on |
| `enhanced_provenance (meeting_id, user_lines_json)` | Which lines of the enhanced notes keep the user's own words. Beside the notes, so the `.md` file stays plain Markdown |
| `inbox_imports (content_hash, file_name, byte_size, meeting_id, status, error, …)` | SHA-256 of the file is the key. `meeting_id` becomes NULL when the meeting is deleted, and the row stays, so a synced file never comes back |
| `settings.stt_language = 'en'` for a database that already has a vault folder and is not in Local-Only mode | Deepgram's default without a language is English, so existing cloud users keep exactly what they have. New installs start with Auto-detect |

## Settings (key/value rows)

`stt_language` (`None` = Auto-detect), `echo_suppression` (off), `disclosure_notice` (text),
`inbox_enabled` (off), `inbox_path`, `inbox_space` (`''`), `inbox_local_only` (off: follow the app's
mode), `inbox_after_import` (`leave`, `move_to_imported`).

## Part 1: hardening (W1)

**Quit.** `tao` 0.38 has no `applicationShouldTerminate:`, so Cmd+Q, the Dock's Quit and logging out
go straight to `applicationWillTerminate`, then `RunEvent::Exit`. Tauri's `ExitRequested` never
fires for them. `quit.rs` adds that method to the running app delegate's class
(`class_addMethod`, at setup, main thread, only if the class does not respond to it yet):

- First call: start the flush, return `NSTerminateLater`. The main run loop keeps running, so the
  web view can still call commands. When the flush ends, or after 1.5 s, call
  `replyToApplicationShouldTerminate(true)` on the main thread, once.
- A call while a flush runs returns `NSTerminateLater` too and starts nothing.
- After the flush: `NSTerminateNow`.
- The flush: emit `flush-before-quit` with a token to the window; the UI saves what is unsaved and
  calls `quit_flushed(token)`. No window, or a window that never finished loading: skip the wait.
- The menu bar item's Quit (`app.exit(0)`) goes through the same flush: `ExitRequested` with a code
  is prevented once, then `app.exit` runs again after the flush. `ExitRequested` without a code
  (the window closed itself after its own save) passes.
- Nothing here waits longer than the timeout. A failed save is logged and quitting goes on.

**Export.** Bytes go to a new sibling file `.<name>.<uuid>.tmp`, `sync_all`, then `rename` over the
destination. If macOS refuses to create the sibling (a protected folder), use
`URLForDirectory:NSItemReplacementDirectory` for the destination, which is on the same volume, then
rename. Never open the existing destination for writing. Every failure removes the temporary file
and leaves the destination as it was. Keep the mode of a file that is replaced.

**Menu bar time.** `NSDateFormatter` with `timeStyle = short` and `dateStyle = none`, which follows
the 12/24-hour switch in System Settings. `menu_model` takes the formatter as an argument, so its
tests do not depend on the Mac. A change of the system setting shows at the next menu refresh.

**Vault folder that goes away.** The worker checks the folder (device, inode) when an event names it,
when a batch finds nothing, and every 12 s. Missing: drop the FSEvents stream, report
`vault-status: missing` once, and look again every 12 s. Back: new stream first, then a full
reconcile, then `vault-status: watching`. A folder that is missing when the app starts takes the
same path instead of an error. While it is missing no meeting is reported as `Missing`, and nothing
is written to the index.

**Subfolders.** FSEvents becomes recursive. A file counts when every part of its path below the vault
is visible (no leading `.`), none is a symlink, and it ends in `.md`. An event for a folder (Finder
reports a renamed folder, not the files in it) schedules a reconcile. The reconcile walks the tree
only when a known meeting file is missing, and never follows a symlink.

## Part 2: audio, transcription, prompts (W2)

**Speaker-bleed gate** (`audio/dsp.rs`, pure; wired in `audio/mod.rs`). Only what goes to speech
recognition is gated. The recording always keeps the microphone as it was.

- Works on 16 kHz blocks of 10 ms on the shared meeting timeline. Microphone blocks wait in a
  preallocated ring until the other track covers the same time, at most 200 ms; after that they
  pass ungated.
- Echo level predicted for a block: the largest `Others` RMS in the lag window (default 10 to
  120 ms: the process tap hears audio before the output device plays it), times a coupling factor
  learnt from stretches where only `Others` speaks (falls fast, rises slowly, with a ceiling).
- Suppress when `Others` is active, dominates, and the microphone is not above the predicted echo by
  a margin. Open at once on excess, with a short look-back so that a first syllable is not cut;
  close only after a sustained stretch. Gain moves on a ramp.
- `Others` silent, or the setting off: samples pass bit for bit.
- No allocation per block, no locks: one `AtomicBool` for the switch, which works mid-recording.

**Glossary.** Up to 200 terms of at most 60 characters, with an optional hint of at most 120.
`stt/glossary.rs` builds what each engine gets: Deepgram `keyterm` parameters (a bounded number and
a bounded URL; never `keywords`), and a Whisper `initial_prompt` of bounded length. The hints go to
language models only. `llm::grounding` adds a short "Terminology" block for enhancement and recipes.
A term never goes anywhere the meeting's own text may not go.

**Whisper and prompts.** An initial prompt can come back as text on a clip without speech. A segment
that only repeats the prompt's terms and has a doubtful score is dropped.

Checked in Deepgram's docs on 2026-12-24: `keyterm` is limited to 500 tokens per request, 20 to 50
terms are recommended, several terms repeat the parameter, and it works with `language=multi`, live
and for files. Nothing is said about a URL limit, so ours is 50 terms and 2,000 encoded characters.

**Language.** One setting for both engines. Auto-detect is `language=multi` for Deepgram's live
stream, `detect_language=true` for its files, and no language for Whisper. An ISO code is checked
against one list in `contracts.rs`. (Deepgram: without `language` it assumes English; language
detection is for files only, 35 languages; `multi` is billed at the multilingual rate.)

**Transcribe again** (`retranscribe.rs`). `retranscribe_meeting(id, options)`: engine, model,
language.

- Refused while that meeting records, while another run is going, and when the audio is gone or
  expired.
- `privacy::check_retranscribe`: a Local-Only meeting can never use the cloud, whatever the mode:
  `PrivacyLocked`, no override. In Local-Only mode another meeting gets `CloudBlocked`.
- A `me_others` recording keeps its two tracks: Deepgram with `multichannel=true` (each utterance
  then has a `channel` number), Whisper one channel at a time, through the bleed gate when that
  setting is on. Deepgram's docs do not say whether `diarize_model` works together with
  `multichannel`: the parser must cope with no `speaker`, and then labels the right channel
  "Others".
- Nothing changes until the new transcript is complete. Then one transaction replaces the segments
  (their FTS rows follow by trigger), the memory chunks, and the speaker rows, whose labels no
  longer mean the same voices. Raw notes, anchors, enhanced notes, commitments, markers and recipe
  outputs stay. An empty result is an error and changes nothing.
- Then speakers and embeddings run as after a recording.

**Who wrote what.** The prompt asks the model to start each line that keeps one of the user's notes
with `{me}`. The parser removes every marker before anything is saved. A line counts as the user's
only if it also shares enough words with a raw note line, so a wrong marker cannot claim one.
What is stored is a normalized key per line, so an edit elsewhere in the file does not shift it.
`MeetingDetail.enhanced_origins` has one entry per line of the enhanced notes, or is empty for notes
enhanced before Phase 4.

## Part 3: Spaces, calendar, MCP (W3)

- A Space is a folder path below the vault, at most 8 parts, each a valid visible folder name.
  Listed: every first-level folder, every folder that holds a meeting, and every configured one that
  exists. Create, rename, delete only when empty, set a default recipe.
- `create_meeting_in(title, status, options)`: Space and Local-Only per meeting. A Space whose
  folder is gone falls back to the vault folder; recording always starts.
- Move: under the Store lock; source and target checked part by part for symlinks and against the
  canonical vault; a free name is reserved with `create_new`, then `rename` onto it; the row is
  updated, and the file goes back if that fails. Only inside one vault folder. Never while the
  meeting records. The file's bytes do not change.
- The watcher sees both halves of a move. The old path belongs to no meeting any more and the new
  path matches its row, so nothing is reported.
- `sync_vault_file` accepts files in subfolders and keeps `space` in step with `vault_path`.
- Ask Memory takes a scope: all, one Space with its subfolders, or the vault folder itself. The
  filter is in the SQL of both rankings, before the top 50 are taken.
- MCP: `space` on search hits and meetings, and an optional `space` filter. Never a host path.
- `calendar/join.rs`: finds one join link in an event's URL, location, then notes. HTTPS only, no
  user name or password, no other port, and a host list for Zoom, Google Meet, Teams and Webex with
  the path each one uses for joining. One level of Outlook Safe Links is unwrapped, and the inner
  address must pass the same check. The address often holds a passcode, so it stays in Rust:
  `CalendarEvent` tells the UI only which service it is, and neither the calendar cache nor MCP gets
  the address.
- `join_meeting(event_id)` opens it with `NSWorkspace`. Join & Record joins first, then records.

## Part 4: Audio Inbox (W4)

- `inbox/`: FSEvents on one folder, not its subfolders; `.m4a`, `.mp3`, `.wav`, `.mp4`; never hidden
  files, symlinks or the vault's own files.
- A file is ready when its size and modification time have not changed for 4 s, it is not empty, it
  is not a cloud placeholder (`SF_DATALESS`, `.icloud`), and it is the same before and after
  hashing.
- SHA-256 in chunks. A hash already in `inbox_imports` is not imported again, whatever its name.
- One import at a time, and none while a recording runs: local models are shared.
- No key or no local model: nothing is created; the inbox says what is missing and tries again when
  Settings change. A file macOS cannot read as audio is recorded as failed and not tried again until
  it changes.
- Audio converted but transcription failed: the meeting stays, marked failed, with its audio, so it
  can be transcribed again. This also changes the normal import, which used to delete the audio.
- `inbox_local_only`, or Local-Only mode, makes the meeting Local-Only, with a local engine only.
- After an import: leave the file, or move it to `Imported/` beside it under a free name. The inbox
  never deletes or overwrites a file.
- An import cut off by a crash or quit continues into the same meeting at the next start.
- A folder that goes away is looked for again every 15 s, as the vault is.

## Frontend (W5, Wave 2)

All new settings live in the on-demand settings tabs, and the transcribe-again and Space dialogs are
on demand too. Startup gets the Space filter, Join & Record and the quit listener only.

## Order and checks

Stage 1: W1 to W4 in parallel worktrees from the Wave 0 commit. Gate 1 merges W1, W3, W2, W4 (W3
before W2 because both touch `storage/`), with the full checks before every merge. Stage 2: W5. Stage
3: QA-1 (backend) and QA-2 (frontend) by a model that did not write the code. At most two fix rounds.

## Risks for the challenger

1. `NSTerminateLater` runs the main loop in `NSModalPanelRunLoopMode`. Do Tauri events reach the web
   view, and do its commands reach Rust, in that mode?
2. `class_addMethod` on tao's delegate class, and what happens on `app.exit(0)` in the middle of it.
3. The gate learning a wrong coupling while both people talk, and cutting quiet speakers.
4. Memory and FTS replaced in one transaction while the insights queue re-indexes the same meeting.
5. A Space folder renamed in Finder while a recording in it runs.
6. A vault with tens of thousands of notes: the cost of a recursive reconcile.
7. An inbox folder inside the vault, or the vault inside the inbox.
8. iCloud files that are listed with their full size and not downloaded.
9. `{me}` markers inside code, tables, headings, or repeated by the model.
10. Join links in HTML notes, and look-alike hosts.

## Stage 0b: what the challenger changed

Gemini Neon (Medium) read the plan against the code and the installed crates: 16 findings, all
taken. Where this table and the text above differ, the table is right.

| # | Finding | Decision | Where |
|---|---|---|---|
| 1 | Another app can cancel a logout after our flush. "Flushed" would then last forever and the next Cmd+Q would lose text | The quit state goes back to idle right after the reply | W1 |
| 2 | AppKit reads which methods a delegate has when it is set, before `setup` runs | After `class_addMethod`, set the same delegate again | W1 |
| 3 | `app.exit(0)` during a pending `terminate:` stops the run loop underneath it | The menu bar item's Quit calls `NSApp.terminate(None)`: one state machine for every way to quit. `ExitRequested` with a code stays guarded for anything else | W1 |
| 4 | The other track often sends nothing while silent, so the gate would delay speech; and `advance_silence` would overtake samples waiting in the gate | A block waits at most 60 ms and not at all once the other track is known to be silent; waiting samples leave before any jump of the timeline | W2 |
| 5 | One deleted meeting would make every folder event walk the whole vault | An event for a folder looks only below that folder. The whole vault is walked at start, on return and when FSEvents says it lost events; at most 8 levels deep, never opening a file that is only in iCloud | W1 |
| 6 | A Space renamed in Finder during a recording made finishing fail, and the audio was lost | Metadata is stored even when the file is not found; the watcher follows | Wave 0 |
| 7 | Indexing that read the old transcript could write it back after a new one is in; stale names in the file | The final transaction runs under the `insights` lock, then `sync_people` | W2 |
| 8 | Whisper is shared: transcribing again would starve a live local recording; audio could be purged meanwhile | Local engines are refused while anything records. `AppState::retranscribing` makes purge and delete answer `Busy` | Wave 0, W2 |
| 9 | Turning the inbox on for a folder with 500 recordings would upload them all; an inbox on our own audio folder would feed itself | Files that are there when it is turned on are left alone until the user asks ("Import N existing files"). The vault, anything in it, and our audio folder are refused | Wave 0, W4 |
| 10 | Resuming contradicts "a known hash is not imported again" and `recover_interrupted` | Only `imported` and `failed` are final; an `importing` row resumes. The audio is recorded before transcription starts | Wave 0, W4 |
| 11 | A sibling temporary file can raise a folder permission prompt | Kept, because it is what was asked for and the only way that never harms the old file; then the replacement folder; then, only for a file that does not exist yet, a direct write. An existing file is never opened for writing | W1 |
| 12 | `{me}` turns up after list marks, twice, or in code; the same line can appear twice | Marks are taken out after Markdown prefixes, outside code only; a line is stored with its occurrence. The UI maps origins by source line | W2, W5 |
| 13 | A learnt echo level survives a change to headphones | It is reset whenever either device changes, and only falls fast | W2 |
| 14 | Folder names differ by case or Unicode form | `resolve_space` returns the spelling on disk, and that is what is stored | Wave 0 |
| 15 | Quitting mid-recording waited up to 90 s for the last words before the audio was on record | The audio is on record first; quitting then waits 4 s at most | Wave 0 |
| 16 | Opening the call first hides our own errors behind it; invitations contain `&amp;` and regional Safe Links | Recording starts first, then the call opens. The parser unescapes and handles every Safe Links region | Wave 0, W3 |

Confirmed as sound: the migration on `STRICT` tables, the startup budget, one copy of the path rules
and of the import pipeline, keeping join links in Rust, and gating only what speech recognition
hears.
