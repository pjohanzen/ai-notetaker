# Phase 3.5 plan: daily-driver polish

Base: `main` at `b9ede6a` (Phase 3 complete). Status labels: COMPLETED, PLANNED, WAITING ON
EXTERNAL PARTY, FUTURE / OPTIONAL.

Four pieces, each behind a toggle where it changes behaviour:

1. A menu bar item with passive meeting detection and an optional global hotkey.
2. A vault watcher that brings outside edits of meeting files into SQLite, FTS5 and memory.
3. Copy for Docs/Slack (HTML and plain text at once), Copy Markdown, and Export `.md`.
4. A first JavaScript chunk under 115 kB gzipped, and a clean layout at 820 px.

Budgets: `.app` under 12 MiB (now 9.02 MiB), idle app memory 25 to 40 MB (now 29 MB), first JS
chunk under 115 kB gzip (now 148.06 kB, one chunk). No Accessibility permission, no new
permission prompt of any kind, no `features = ["full"]`, system SQLite, no new npm package.

## Crates and macOS APIs, checked in installed sources (Stage 0)

| Need | Choice | Checked | New crates on macOS |
|---|---|---|---|
| Menu bar item | Tauri feature `tray-icon` (`tray-icon` 0.27, through `tauri::tray`) | `TrayIconBuilder::icon_as_template`, `TrayIcon::set_title`, `set_menu`, `set_visible`, `show_menu_on_left_click` in tauri 2.13.1 `src/tray/mod.rs` | `tray-icon`, `objc2-core-graphics` (was in the lock already) |
| Tray images | `tauri::include_image!`, decoded at build time | `tauri/src/lib.rs` re-exports it from `tauri-macros`; no `image-png` feature needed | none |
| Vault watcher | `notify` 8.2.2, `default-features = false`, `macos_fsevent` | FSEvents through `objc2-core-services` | `notify`, `notify-types`, `objc2-core-services` |
| Debounce | Our own, pure and testable | `notify-debouncer-mini` 0.7 pulls `tempfile` into the release build | none |
| Rich copy | `objc2-app-kit` 0.3.2 with `NSPasteboard` | already compiled for the web view with `NSPasteboard`; we only name the headers. `clearContents`, `setString:forType:` with `NSPasteboardTypeHTML` and `NSPasteboardTypeString` | none |
| Markdown to HTML | `pulldown-cmark` 0.13.6, `default-features = false`, `html` | raw HTML events are turned into escaped text by us, never passed | `pulldown-cmark`, `pulldown-cmark-escape`, `unicase` |
| Save panel | `tauri-plugin-dialog` (already a dependency), from Rust | `DialogExt::dialog().file().blocking_save_file()`; the web view never names a path to write | none |
| Global hotkey | `global-hotkey` 0.11.0, used directly (not the Tauri plugin) | `platform_impl/macos/mod.rs`: ordinary keys use Carbon `RegisterEventHotKey` (no Accessibility). Media keys use `CGEventTapCreate`, which needs Accessibility: we only ever register three fixed letter-key presets, so that path is unreachable | `global-hotkey` (its `keyboard-types` 0.8.3 is muda's) |
| Mic in use | `kAudioDevicePropertyDeviceIsRunningSomewhere` on the default input device, plus a listener on `kAudioHardwarePropertyDefaultInputDevice` to follow device changes | objc2-core-audio 0.3.2 (already a dependency). A probe on this Mac read both with no prompt (device 88, running 0) | none |
| Which app | Optional: `kAudioHardwarePropertyProcessObjectList`, `kAudioProcessPropertyIsRunningInput`, `kAudioProcessPropertyBundleID` | Probe: readable, but `historicalaudiod` (no bundle id) reports input running while the device is idle. Only for naming the app, never as the trigger; skip processes without a bundle id and this app's own pid | none |

Macro-level delta: `Cargo.lock` 479 → 499 packages (11 of them Linux or Windows only). The macOS
dependency graph grows 299 → 308. Expected binary growth: about 0.3 to 0.6 MB (pulldown-cmark is
the largest). No notification permission: detection shows an in-app banner and changes the menu
bar item; it never calls `UNUserNotificationCenter`.

## Settings (no migration: four more keys in the `settings` table)

| Key | Type | Default | Notes |
|---|---|---|---|
| `tray_enabled` | bool | true | Menu bar item shown. |
| `keep_running_in_tray` | bool | false | Closing the window hides it. Only honoured while `tray_enabled`; otherwise closing quits as today, so nobody is trapped. |
| `meeting_detection_enabled` | bool | true | Reads only whether the mic is in use. Never records on its own. |
| `global_hotkey` | `Option<HotkeyPreset>` | None | `ctrl_option_r` (⌃⌥R), `ctrl_option_cmd_r` (⌃⌥⌘R), `option_shift_cmd_r` (⌥⇧⌘R). |

An unreadable stored value falls back to the default, except `global_hotkey`, which falls back to
off.

## Events (Rust → UI)

| Name | Payload | When |
|---|---|---|
| `meeting-detected` | `MeetingDetection { id, started_at, app_name?, event? }` | Mic in use for 3.5 s by something else, not suppressed |
| `meeting-detection-cleared` | `DetectionCleared { id, reason }` | Mic idle, recording started, dismissed, snoozed, or detection turned off |
| `vault-meeting-updated` | `VaultMeetingUpdated { meeting_id, change, title_changed, raw_changed, enhanced_changed, meeting }` | An outside edit, move or deletion of a meeting file was taken in |
| `recording-changed-outside` | `OutsideRecording { meeting?, recording, error? }` | The menu bar item or the hotkey started or stopped a recording, or failed to |

`recording-state` keeps its meaning. The UI opens a meeting started from the menu bar through
`recording-changed-outside`, never by guessing from `recording-state`.

## Commands (UI → Rust)

| Command | Returns | Notes |
|---|---|---|
| `meeting_detection()` | `MeetingDetection \| null` | For a window opened after the detection |
| `dismiss_meeting_detection(id)` | — | Until the mic goes idle, and for that calendar event |
| `snooze_meeting_detection(id)` | — | No prompt for 30 minutes |
| `copy_note(meeting_id, source, format)` | — | `source`: enhanced, raw, or a recipe run of that meeting. Read from the Store, never from the web view. `format: rich` writes HTML + plain text without citations; `markdown` writes the Markdown with citations as plain text. Fails loudly if the pasteboard refuses |
| `export_note(meeting_id, source)` | file name or null (cancelled) | Native Save panel from Rust; Markdown with citations |

## Modules and owners

| Path | Owner | Holds |
|---|---|---|
| `src-tauri/src/tray/` | W1 tray-detection | Menu bar item, menu, recording indicator and timer, hotkey |
| `src-tauri/src/detect/` | W1 tray-detection | Mic listener, calendar match, state machine, commands |
| `src-tauri/src/watcher/` | W2 vault-watcher | Self-write registry, debounce, FSEvents loop, retarget |
| `src-tauri/src/storage/vault_sync.rs` | W2 vault-watcher | `impl Store` methods that take in an outside edit |
| `src-tauri/src/export/` | W3 export-clipboard | Markdown → HTML and plain text, citation stripping, pasteboard, commands |
| `src/components`, `src/hooks`, `src/stores`, `src/lib`, `vite.config.ts` | W4 frontend-perf-layout | Lazy chunks, 820 px layout, the new UI |
| everything else | Opus | Contracts, wiring in `lib.rs`, `commands.rs`, `session.rs`, `storage/vault.rs`, `insights.rs`, `agenda.rs` |

## Wiring (Opus, Wave 0 stubs then Gate 1)

- `commands.rs`: start and stop move into `start_recording_now(app, title, event_id)` and
  `stop_recording_now(app)`, used by the IPC commands, the menu bar and the hotkey. Both tell
  `tray` and `detect` (recording started or stopped). `save_settings` applies tray, detection,
  hotkey and the watcher's folder after saving.
- `storage/vault.rs`: `write_atomic` and `create_meeting_file` call
  `watcher::note_self_write(path, bytes)` before the file appears (before the rename), so the
  event can never arrive first.
- `insights.rs`: `notes_edited_outside(app, meeting_id, local_only)`: rebuild chunks (no
  network), then embed only when the meeting is not Local-Only. The embed path already leaves
  Local-Only chunks out for any provider off this Mac.
- `lib.rs`: start watcher, tray, detection after the Store; `CloseRequested` hides instead of
  closing when `tray_enabled && keep_running_in_tray`; `RunEvent::Reopen` shows the window;
  `RunEvent::Exit` stops the recording, helpers, detection listener, watcher and hotkey, in that
  order.
- `agenda.rs`: `Agenda::events_snapshot()` for the menu bar and the calendar match; a calendar
  change also refreshes the menu.

## Detection state machine (pure, `detect/state.rs`)

Inputs: mic running or idle (with time), our recording started, our recording stopped, tick,
dismiss, snooze, setting off. Rules:

- A span is one continuous stretch of the mic in use. A prompt needs 3.5 s of it.
- Never while we record. After we stop, 10 s of cooldown; and if the mic is still in use then,
  that span counts as dismissed (the meeting the user just recorded).
- Dismiss lasts until the mic goes idle; it also covers the matched calendar event, so a new span
  for the same event does not prompt again.
- Snooze: no prompt for 30 minutes, whatever the mic does.
- Mic idle clears an open prompt. Turning the setting off clears it and removes the listener.
- Gaps shorter than 2 s do not end a span (calls renegotiate devices).

## Watcher rules (`watcher/`, `storage/vault_sync.rs`)

- Only `.md` files directly in the vault folder (the app writes no subfolders); never temp files
  (`.<name>.<uuid>.tmp`) or hidden files.
- Debounce per path: 600 ms of quiet, at most 2 s from the first event.
- Self-write registry: canonical path → hash of the bytes written, kept 10 s. A file whose current
  hash matches is ours. Paths are canonicalized on both sides (`/var` vs `/private/var`).
- Identify the meeting by the frontmatter `id`, then by path. A known id at a new path whose old
  path is gone is a move: update `vault_path`. A known id while its old path still exists is a
  copy: ignore it.
- Take in only the title and the two note sections. Never status, duration, `audio_path` or
  expiry from a file: those stay the app's.
- Unparsable frontmatter, missing markers in a file that had them, or an empty file: skip and keep
  the index as it was. Never delete a row.
- A missing file: report `missing` and change nothing.
- Unchanged content (same as `notes_fts`): report nothing.
- On start, on retarget and on an FSEvents rescan flag: reconcile every meeting file once, in the
  background.
- Local-Only meetings: FTS5 and chunks only. The watcher never starts an embedding for them.

## Copy rules (`export/`)

- HTML from pulldown-cmark with tables, strikethrough and task lists. Raw HTML and inline HTML
  become escaped text. Links only for `http`, `https` and `mailto`; anything else becomes text.
  Images become their alt text. No `style`, no `class`, no `id`.
- Citations `[MM:SS]` (two or more minute digits) are removed outside code spans and fences, with
  the space before them, and a line left with only spaces is dropped. `[[n]]` memory markers do
  not appear in notes.
- Plain text for Rich: headings, paragraphs and list items as lines, bullets as `- `, numbers kept,
  emphasis markers removed, links as `text (url)`.
- One `clearContents` then both types; if either `setString:forType:` returns false, the copy
  fails with an error. Run on the main thread.

## Frontend plan (W4)

- `React.lazy` for `SettingsDialog`, `RecipesTab`, `MemoryPanel`, `CopilotPanel`,
  `CommitmentsTab`, `MeetingBriefView`, `PermissionDialog`, `ConfirmDialog`, `EnhancedNotes` and
  everything that imports `marked` or `dompurify`. Each behind a quiet `Suspense` fallback of the
  same size, so nothing jumps.
- 820 px: below `lg`, narrower sidebar and rail, top bar that never squeezes the title (it takes
  its own row or the actions compact), tabs fully visible with Co-Pilot open while recording.
- New UI: Settings → General switches (menu bar item, keep running, detection, hotkey preset); a
  split copy button on Enhanced notes and on each recipe output; the Meeting detected banner
  (Start, Snooze 30 min, Dismiss); the File changed on disk banner (Reload, Keep mine) shown only
  when the open meeting has unsaved raw-note edits and the file's raw notes changed. While it is
  shown, autosave waits.

## Edge cases to challenge

1. The hotkey or menu bar starts a recording while the window has unsaved notes for another
   meeting: the UI must save them to that meeting before switching.
2. Two starts at once (hotkey and button): the session mutex already rejects the second.
3. Quit while recording from the menu bar: the exit handler finalizes the file. Quit while the
   Save panel is open.
4. Device change mid-span (AirPods connect): rebind the listener without a false prompt.
5. Core Audio listener teardown while a callback runs: the callback only sets an atomic or
   sends on a bounded channel; the boxed context is freed after removal.
6. An editor that saves by writing a new file and renaming it over ours (Obsidian, VS Code): one
   debounced event at the final path.
7. iCloud or Dropbox vaults: FSEvents may report late or coalesced; reconcile on rescan.
8. A user edit arriving between our write and its event: hash differs, so it is taken in.
9. Watcher thread and the UI saving at the same time: both go through the Store mutex; the UI's
   save rewrites only the raw section, so an outside change to enhanced notes survives.
10. MCP reads through its own read-only connection; WAL makes each committed change visible on
    the next query.
11. Vault folder changed while the watcher processes a batch.
12. HTML copy of a note containing `<script>`, `javascript:` links, or a citation inside code.
13. 820 px with Co-Pilot open while recording, in light and dark.

## Stage 0b: what the plan challenger found, and what changed

Gemini Neon (Medium), read-only, 15 findings. All but one were taken; the autosave race got a
stronger fix than the one proposed.

| # | Finding | Decision |
|---|---|---|
| 1 | `AudioObjectRemovePropertyListener` does not wait for a callback already running, so freeing its context after removal can be a use after free | Taken. Detection uses `AudioObjectAddPropertyListenerBlock` on a private serial dispatch queue with a block that owns an `Arc`; no raw context pointer. (The Phase 1 `DefaultDeviceListener` has the same pattern: recorded as FUTURE / OPTIONAL hardening.) |
| 2 | `read_doc` accepts a file with an unclosed `---` or no markers, and `VaultDoc`'s layout is private | Taken. Wave 0 adds `VaultDoc::has_frontmatter`, `has_raw_markers()`, `has_enhanced_markers()`, `frontmatter_str()`. The watcher skips a file without frontmatter or raw markers, and one that lost its enhanced markers while the index still has enhanced notes |
| 3 | A path that does not exist yet cannot be canonicalized; one hash per path misses two quick writes | Taken. Canonicalize the parent and join the file name; keep every hash written in the last 10 s |
| 4 | `useBackendEvents` sets `allowClose` once and never resets it, so after a close-to-tray hide every later close skips saving | Taken: W4 |
| 5 | pulldown-cmark's HTML writer emits `style` and `class` and passes raw HTML and any URL; `[`, `]` split text events so citations are missed | Taken. Our own emitter over parser events, `TextMergeStream` before stripping, seconds 00 to 59 only. The `html` feature is dropped (one crate fewer) |
| 6 | Autosave (500 ms) can write over an outside edit before the watcher (600 ms) reports it | Taken, with a stronger fix: `save_raw_notes` takes the raw notes the UI last read or saved (`base_raw_notes`) and returns `Conflict`, writing nothing, when the file holds something else. No timing can lose an edit. The UI also refuses to flush while a conflict is open |
| 7 | Carbon hotkey calls belong on the main thread; a shortcut already taken is reported only after saving; releases would toggle twice | Taken. `tray::set_hotkey` runs on the main thread, is called before saving with no lock held, and saving fails with the old shortcut kept; only presses count |
| 8 | Telling detection about our recording after capture starts lets our own microphone count | Taken. `detect::recording_started` comes before `Session::start` (undone on failure); `recording_stopped` right after the stop is decided, before the transcript flush |
| 9 | `FsEventWatcher::stop` spins until its run loop is idle, so a blocking event handler deadlocks retarget and quit | Taken. The notify handler only sends on an unbounded channel; retarget runs on a blocking thread |
| 10 | A symlink in the vault could point a meeting's `vault_path` outside it | Taken. Symlinks are skipped, and a move is accepted only when the new parent is the vault folder itself |
| 11 | The Save panel blocks its thread; holding the Store lock meanwhile freezes everything | Taken. Read the note, release the lock, then the panel on a blocking thread |
| 12 | 820 px: the tab strip's `pl-[68px]`; lazy imports must keep named exports; empty fallbacks make rails jump | Taken: W4 |
| 13 | Contract gaps (types, global registry, read files outside the Store lock, no-microphone Macs) | Taken. `objc2-app-kit` was already in the uncommitted Cargo.toml |
| 14 | `icon_as_template` is deprecated in Tauri 2.13 | Taken. `icon_templated`, `set_icon_templated` |
| 15 | Guard outside-edit indexing to finished meetings; tidy titles from frontmatter | Taken (the guard was already in `notes_edited_outside`) |

Not taken: lowering the watcher's debounce below autosave. With the base check it is not needed,
and 600 ms stays inside the 500 to 800 ms the brief asks for.

## Found while writing the W4 brief (Opus)

- **Close to the menu bar would quit the app.** Tauri 2.13's JS `onCloseRequested` wrapper calls
  `destroy()` whenever the handler does not call `preventDefault()`, after Rust has already hidden
  the window. W4 must call `preventDefault()` whenever keep-running is on, and leave the hiding to
  Rust (brief section 8). QA-2 tests the handler with a mocked window; Opus closes the window of
  the real app in the final check.
- **The save base is exact.** `wrap_section` writes `START\n{text}\nEND` and `find_section` strips
  exactly one newline on each side; CRLF is normalized on write and on compare. So the raw notes
  the UI last saved or loaded equal the file's raw section, and the conflict check gives no false
  alarms.
- **The entry's biggest cut is `marked` + `dompurify`** (about 21 + 13 kB gzip). `CopilotPanel`
  pulls them in only through `formatMemoryCitationLabel`, so the pure citation helpers move to
  `lib/citationLabels.ts`.
