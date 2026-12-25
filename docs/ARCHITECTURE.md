# Architecture

A local-first macOS desktop app built with Tauri v2: no server, no sidecar binaries. Local
models, and the MCP server, run in short-lived second copies of the app itself.

```
 mic ─────► HAL input ──┐                                ┌─► stereo AAC .m4a (L = me, R = others)
                        ├─► ringbuf ─► capture worker ───┤
 system ──► process tap ┘   (bounded)   resample, VAD,   ├─► 16 kHz frames ─► Deepgram (one socket per track)
                                        meters           └─► levels at 12.5 Hz ─► UI
                                                                    │
 React UI ◄── events ── session.rs ◄── SttEvent (bounded) ◄─────────┘
    │                      │
    └── commands.rs ───────┴──► storage: vault .md files + SQLite FTS5
```

## Contract files (architect-owned, read-only for workers)

| File | Holds |
|---|---|
| `src-tauri/src/contracts.rs` | Shared types, traits, event names, limits |
| `src-tauri/src/{commands,session,lib,main}.rs` | IPC commands, live session, startup |
| `src-tauri/src/{insights,agenda}.rs` | Phase 2 commands and background work |
| `src-tauri/src/helper.rs`, `audio/reader.rs`, `storage/people.rs` | Shared by several Phase 2 tracks |
| `src-tauri/src/{privacy,secrets}.rs` | What may leave the Mac; the Keychain (Phase 3: webhook gates and accounts) |
| `src-tauri/src/llm/mod.rs`, `calendar/mod.rs`, `calendar/brief.rs` | Prompt grounding; briefs, also from the index for MCP |
| `src-tauri/src/storage/{mod,db,search,calendar_cache}.rs` | Store, migrations, settings, scoped search, calendar cache |
| Public signatures in `src-tauri/src/{mcp,recipes,webhooks,copilot}/mod.rs`, `*/commands.rs` and `storage/workflow_repo.rs` | Phase 3 contract: the owning worker fills in bodies and keeps every signature |
| Public signatures in `src-tauri/src/{tray,detect,watcher,export}/mod.rs`, their `commands.rs`, and `storage/vault_sync.rs` | Phase 3.5 contract, the same way |
| `src-tauri/src/storage/vault.rs`, `src-tauri/icons/tray/` | The vault file format and its self-write hook; the menu bar images |
| `src-tauri/migrations/` | SQLite schema, one file per version, never edited after release |
| `src-tauri/build.rs`, `.cargo/config.toml`, `scripts/env.sh` | Native build settings |
| `src-tauri/Cargo.toml` | Crates and features (exception: see its macOS bindings block) |
| `src-tauri/tauri.conf.json`, `capabilities/`, `entitlements.plist` | App, CSP, permissions |
| `src/types/ipc.ts` | Typed commands and events for the UI |
| `src/styles.css`, `src/main.tsx` | Design tokens, entry point |
| `package.json`, `vite.config.ts`, `tsconfig.json` | Frontend toolchain |

## Decisions that are easy to get wrong

**Meeting time is the only clock.** Silence gating means Deepgram receives less audio than
was recorded, so its timestamps run slow. Every `AudioFrame` carries the meeting time of
its first sample, and the STT client maps Deepgram's stream time back through that. A
citation that skips this step points at the wrong moment.

**One WebSocket per track.** The tracks are gated independently, and `me` versus `others`
is known from the source, so it is never inferred by diarization. Only `others` is
diarized.

**Notes live in the vault, the rest in SQLite.** The `.md` file is the source of truth for
note text and is re-read on open. Transcript, anchors and settings live in SQLite.

**Raw and enhanced notes are separate sections with separate writers.** Neither write path
can touch the other section.

**Citations** are `[MM:SS]` with uncapped minutes, so 1h15m30s is `[75:30]`.

**Nothing blocks the audio path.** Callbacks only push to a ring buffer. A full channel
drops frames and reports it; it never grows.

**Keys go in, never out.** The UI can save, replace or remove a key and see whether one is
set. No command returns one. The embeddings key has its own Keychain slot, so a language
model key is never sent to a different host.

## Phase 2 decisions

**Local models live in a helper process.** Measured on whisper.cpp: after a model is dropped
in-process, 60 MB or more stays resident and grows with every load. So the app starts its
own executable with `--model-helper whisper|voice`, talks to it over pipes, and ends it after
5 idle minutes. The operating system then takes all of the memory back. It also means a
crash in native model code cannot take a live recording down. Nothing extra is bundled.

**whisper.cpp through `whisper-rs` 0.16 with Metal.** It adds about 2 MB. It needs `cmake` and
the Xcode command line tools at build time, not at run time. `GGML_NATIVE=OFF` with a fixed
CPU baseline matters: the default compiles for the machine doing the build, and that app
would crash on an older Mac.

**Voiceprints use Core ML**, which macOS already has, so no inference runtime is added. The
model is WeSpeaker ResNet34 (CC-BY-4.0, credited in the UI). Clips shorter than its 10 s
window must be repeated to fill it. Padding with silence gave wrong-person matches at 0.93.

**Vectors are `f32` BLOBs compared in plain Rust.** `sqlite-vec` was rejected: it has to be
compiled against and registered with a private SQLite build, and this app uses the one in
macOS. A year of meetings is a few tens of thousands of short vectors, which a linear scan
covers in milliseconds. Vectors from different models are never compared.

**Search always works.** Without an embedding model, or when it fails, memory uses keyword
ranking (FTS5 BM25) and says so. No vector is ever made up.

**Privacy is checked where data leaves, not in the UI.** `privacy.rs` decides, and every
network path asks it. Local-Only never falls back to the cloud: with no local model
downloaded, a meeting records without a transcript and the UI says why. A provider name is
not proof of locality, since Ollama can use a remote address or a cloud-hosted model.

**A meeting recorded in Local-Only stays that way.** The mode is one switch for the whole app,
so each meeting also remembers it. Later, in Cloud Fast, such a meeting is never embedded by a
cloud provider, and enhancing it or quoting it in an answer asks first, as it would have in
Local-Only. `Store::settings_for` is the one place that decides.

**Voices are compared as groups, never clip against clip.** With 8 synthetic voices, 55% of
1 s clips from the *same* person scored under 0.55 against each other, while different people
reached 0.65. `speakers/grouping.rs` therefore starts from clips of 2 s or more, joins groups by
the average of their clips, and only then places the shorter ones. Someone with under 4 s of
speech in a transcript without speakers stays "Others". Every threshold here comes from
synthetic voices, so real calls may need them adjusted.

**Voiceprints are biometric data.** One is stored only when a person names a speaker. It
never leaves the Mac, and deleting the speaker deletes it.

**Calendar access is read-only in practice and local.** EventKit reads what Calendar.app
already has, so there is no OAuth. Briefs quote stored notes; no model writes them.

## Phase 3 decisions

**The MCP server is the same binary.** `ai-notetaker --mcp-stdio` is dispatched in
`run_as_helper`, before Tauri starts: no window, no WebView, no port, and it exits when the
client closes stdin. It uses the official `rmcp` crate 3.17.0 with `server` and `transport-io`
only: no macros, no HTTP transport, no client. A size probe measured +0.83 MB in a release
build (403,232 to 1,231,360 bytes). The same probe completed both lifecycles: a 2024-11-05
`initialize` handshake, and the 2026-07-28 `server/discover` exchange with `_meta`.

**The MCP process reads the database and nothing else.** `Store::open_read_only` opens SQLite
read-only with `query_only`, never migrates, and refuses a database of another schema version.
It never opens vault files, the Keychain, EventKit, recordings or the network. macOS attributes
a child process's Calendar or Documents access to the app that started it, so Claude Desktop
would be the one asking. Notes are read from the copy in `notes_fts`, which the app refreshes
when it saves or opens a meeting, and (from Phase 3.5) when the vault watcher sees another app
edit the file. Search is keyword-only, because embeddings need a network call or a key.

**Upcoming events come from a cache.** On each calendar refresh the app writes the next day of
events to `calendar_cache`, and clears it when access is lost. Event notes are never stored:
they often hold dial-in codes. `get_upcoming_brief` reports how old the cache is.

**Local-Only meetings are hidden from MCP clients** unless Settings → Integrations allows them
(`mcp_allow_local_only`, off by default). The setting is read on every tool call and applied in
SQL, so a speaker or commitment seen only in a hidden meeting is hidden too. MCP never returns
recording or vault paths, voiceprints or secrets, and it has no tool that writes or deletes.

**Webhook secrets stay in the Keychain.** Each webhook has two Keychain items, its signing
secret (`webhook.<id>.signing`) and its header values as one JSON object (`webhook.<id>.headers`).
SQLite holds only the account name and the header names, because headers like
`Authorization` are secrets too. The signing secret reaches the UI once, when the webhook is
created or its secret rotated. Deliveries are signed `v1=` plus the hex HMAC-SHA256 of
`"{timestamp}.{body}"`, with the `aws-lc-rs` the app already links.

**A Local-Only meeting is never sent to a webhook.** `privacy::check_webhook` returns
`PrivacyLocked` for one, whatever the mode, the address or an override, and the UI offers no
override. In Local-Only mode another meeting goes only to a webhook on this Mac, or out once
when the user confirms that one manual send; automatic sends never override. Addresses are
HTTPS, or plain HTTP to 127.0.0.1, `[::1]` or localhost. Requests follow no redirect and use no
proxy. A payload never carries audio, paths or the transcript. A retry rebuilds the payload
from the meeting as it is now, so a delivery log keeps no payload and a deleted meeting is never
sent again.

**Recipes are prompts over one meeting, saved beside it.** The four built-in recipes live in
code, so they cannot be edited. A run is grounded the way enhancement is (`llm::grounding`),
goes through `insights::complete`, so the same Local-Only gates apply, keeps only citations
that point into the transcript, and is saved as a `recipe_runs` row. It never changes the raw
or enhanced notes.

**The co-pilot is local and quiet.** Recall is keyword search (FTS5) over earlier meetings,
ranked up for shared attendees. It runs at most every 45 s, only after new final transcript,
only while the co-pilot is on, and shows at most two quoted cards. No model is called, so it
works the same in Local-Only mode. Agenda suggestions are pills the user confirms; nothing is
checked off by itself. The hotkeys (Cmd+Shift+D, Cmd+Shift+A) are handled inside the window,
not system-wide, so no plugin and no Accessibility permission are needed. An event's notes are
read only to seed its agenda and are never sent to the UI or stored.

**Agendas written before a meeting move to it.** Items added in an upcoming brief belong to the
calendar event until the recording starts, then move to the meeting. Briefs cover the next day,
so on launch the app drops event items still unclaimed after 7 days. A marker takes its text from
the notes line under the cursor when the editor shows the recording meeting, otherwise from
the latest final transcript line; with neither it makes nothing. An action marker is also an
open commitment, and deleting the marker deletes it, with a tombstone.

**A delivery is retried by hand only after it ends.** A delivery tries three times on a timeout,
a refused connection, 408, 429 or 5xx (after 2 s and 8 s) and never on a redirect or other 4xx.
Retry refuses one still pending. A new signing secret is created only after the user confirms,
because the old one stops working at once.

**A deleted commitment stays deleted.** Deleting one, or rewriting its text, records a tombstone
of the meeting and the normalized text; extraction skips tombstoned text, so enhancing again
cannot bring it back. This is a storage change, because deletion and extraction both live in
`storage/memory_repo.rs`.

**Voice strictness moves every voice threshold together.** Balanced is the Phase 2 behaviour.

| Preset | Grouping (`same_voice`) | Auto-name | Suggest |
|---|---|---|---|
| Strict | 0.74 | 0.84 | 0.71 |
| Balanced | 0.68 | 0.78 | 0.65 |
| Relaxed | 0.62 | 0.72 | 0.59 |

The 0.10 lead over the runner-up stays. A change applies to the next analysis; meetings already
analysed keep their speakers.

## Phase 3.5 decisions

The plan, with what the Stage 0 challenger found, is `docs/swarm/phase3.5/PLAN.md`.

**The menu bar item is Tauri's own** (`tray-icon` feature, `tray-icon` 0.27), with two template
images compiled in by `include_image!`, so they follow a light or dark menu bar and need no PNG
decoder at run time. Start and stop from the menu or the global shortcut go through
`commands::recording_from_outside`, the same code as the window's buttons, and the window hears
about it from `recording-changed-outside`. Closing the window hides it only while the item is
shown and "Keep running in menu bar" is on; the Dock icon and the menu bring it back, and Quit
always quits, finalizing a running recording first.

With the item hidden or "Keep running" off, the close button closes the window and so quits.
Tauri leaves that to the web view once it listens for the close: its wrapper destroys the window
after our handler, which needs `core:window:allow-destroy` in the capabilities. The handler only
stops it while notes are unsaved. With "Keep running" on, the handler prevents the close before
its first `await`, or the wrapper would destroy the window Rust has just hidden.

A menu refresh is numbered before it reads anything, so an older one never overwrites a newer one.
It never waits for the main thread: quitting joins the detection thread from there. Setting a menu
closes the open one, so an unchanged menu is left alone.

**The global shortcut needs no permission.** `global-hotkey` 0.11 registers letter keys with
Carbon `RegisterEventHotKey`. It would use an event tap, which needs Accessibility, only for
media keys, and the three presets (⌃⌥R, ⌃⌥⌘R, ⌥⇧⌘R) are letter keys. The Tauri plugin is not
used: it adds a JavaScript API the app does not need. A shortcut another app holds is refused
before Settings are saved.

**Detection reads one Core Audio flag.** `kAudioDevicePropertyDeviceIsRunningSomewhere` on the
default input device says whether any app uses the microphone; reading it needs no microphone
permission and starts no capture. Listeners are blocks on a private dispatch queue, so removing
one while it runs is safe. The name of the app comes from Core Audio's process objects when
there is one with a bundle id; system daemons such as `historicalaudiod` report input with none.
A prompt needs 3.5 s of use by something else, never while we record, not for 10 s after, and
never again for a dismissed stretch or event; Snooze silences it for 30 minutes. It is a banner
in the window and a line in the menu, never a notification, so no permission is asked and focus
never moves.

**The vault watcher takes in outside edits, and never our own.** FSEvents through `notify` 8,
with our own debounce (600 ms of quiet, at most 2 s): `notify-debouncer-mini` would put
`tempfile` in the release build. A write in `storage/vault.rs` that also updates the index first
records the file's canonical path and the hash of its bytes, and a file that hashes to something
we wrote in the last 10 s is ours. A write that only changes metadata (status, duration, audio)
is not recorded: it carries the notes back as it found them, possibly with an outside edit the
index has not seen, so the watcher compares it and normally finds nothing. Such a write also keeps
the title it finds in the file. A meeting is found by its frontmatter `id`, then its path; only the title and
the two note sections are taken from a file, never status, duration, recording path or expiry.
A file without complete frontmatter or its markers is left alone, a deleted one is reported and
nothing is deleted, and a symlink is never followed. `notes_fts` is updated in the same call, so
MCP sees the edit within a second; memory chunks follow through the insights queue. A Local-Only meeting
is never followed by an embedding run.

Only the watcher and `open_meeting` (the window opening a meeting) put an outside edit into the
index, and both see to what follows. Every other read (`Store::meeting`: copy, recipes, webhooks,
enhancement) returns the file's text and leaves the index alone. If such a read updated the index,
the watcher would find nothing left to report, and memory and the open window would miss the edit.
Taking in an outside edit also forgets our own recent writes of that file, so undoing the edit in
the other app is seen as well.

**A raw-notes save names what it replaces.** `save_raw_notes` takes the raw notes the window
last read or saved. If the file holds anything else, another app changed it: the save returns
`Conflict` and writes nothing, and the window offers Reload or Keep mine. So no timing between
autosave and the watcher can lose an outside edit.

**Leaving the open notes goes through one door.** `leaveNotes` in `appStore` runs before another
meeting opens, a recording starts (here or outside the window) or the window closes. It saves
until nothing is unsaved, because typing goes on while a save runs. While the outside-edit banner
is open it refuses. When a save fails for another reason it asks, so a missing file cannot keep a
person stuck. The open meeting changes only once the next one has been read, so text on screen and
`activeMeetingId` always belong together. Text that comes from disk clears the undo history:
undoing past it would write the replaced text back.

"Leave without saving" gives up one version of the text for one attempt (`givenUpVersion`). The
notes stay marked unsaved until something else has taken their place, so a switch that then fails
does not leave text on screen that looks saved. In the outside-edit banner the last choice counts
(`conflictChoiceSeq`): Reload and Keep mine never both run, and text typed while Reload reads stays,
with the banner. `notesModel.qa.test.ts` plays 2,000 random orders of clicks, saves, reads, failures
and outside edits against the store and checks after every step that no typed text is lost or
saved to another meeting.

**The window loads what it shows.** `React.lazy` for Settings and each of its tabs, Enhanced
notes, Commitments, Recipes, the brief, Memory, Co-Pilot and the two dialogs. The code that needs
`marked` and `dompurify` is `lib/citations.ts`, which nothing loaded at startup imports; labels
that need neither are in `lib/citationLabels.ts`. Below Tailwind's `lg` (1024 px) the side panels
narrow and the top bar's buttons move to a second row when the title would get less than 160 px.
The tab strip and the notes' footer now start where the notes' text starts, at every width.

**Rich copy is built in Rust from what is saved.** `pulldown-cmark` without its HTML writer: our
own emitter writes plain semantic tags, escapes any HTML in the notes, keeps only `http`,
`https` and `mailto` links, and writes no `style`, `class` or `id`. "Copy for Docs/Slack" puts
HTML and plain text on the pasteboard together, without `[MM:SS]` citations; "Copy Markdown"
keeps them. A refused pasteboard write is an error. Export opens the Save panel from Rust, so
the web view never names a path to write.

**Size.** The new crates on macOS are `tray-icon`, `global-hotkey`, `notify`, `notify-types`,
`objc2-core-services`, `objc2-core-graphics`, `pulldown-cmark` and `unicase` (`Cargo.lock` 479 →
498 packages; the rest are Linux or Windows only). No npm package.

## Phase 4 decisions

**Spaces.** A Space is a folder of the vault, and the folder is the truth: nothing has to be
created in the app first. `meetings.space` holds the path relative to the vault, spelled as on disk,
so Ask Memory and MCP filter in SQL and no host path is ever needed. `storage/spaces.rs` has the only
path rules: relative, visible names, at most 8 deep, and no symlink at any level, whether it points
outside or not. A Space that is gone never stops a recording: the meeting goes to the vault folder.

**A file that is not where it was.** Status, duration and audio are stored even when the meeting's
file cannot be found, because Finder may have just moved its folder. The watcher finds the file by
its id and follows. The audio is on record as soon as the capture ends, before anything slow, so
neither a failed transcription nor being ended during quitting loses it.

**Quitting.** Cmd+Q, the menus, the Dock and logging out all end in macOS's own `terminate:`, which
Tauri does not pass on, so the app answers `applicationShouldTerminate:` itself. It asks the window to
save and quits when that is done, or after a limit when the window does not answer. Notes that cannot be saved
go to a new file beside the meeting, so nothing on screen is dropped and nothing on disk is replaced.

**A vault that goes away.** With the vault folder gone, every file in it looks deleted. The watcher
checks that the folder is still the same one before it makes anything of a change, reports the vault as
missing, looks for it again every 12 seconds, and then reads what changed meanwhile.

**Transcribing again.** Recordings remember that Me is on the left and Others on the right
(`meetings.audio_layout`), so a new transcript keeps them apart. `privacy::check_retranscribe` has no
override: the audio of a Local-Only meeting never goes to the cloud, whatever the mode is now.

**Speaker bleed.** The gate changes only what speech recognition hears. The recording always has the
microphone as it was, so a wrong decision can be undone by transcribing again.

**Language.** New installs detect the language. An app that was set up for the cloud before Phase 4
keeps English, which is what Deepgram assumed until now.

**Join links.** Anyone can send an invitation, so a link in one is not trusted: HTTPS, a fixed list of
hosts and paths, opened only on a click. It often holds a passcode, so it stays in Rust. The window,
the calendar cache and MCP get only the name of the service.

**The Audio Inbox** never deletes or changes a file. What was in the folder when it is turned on is
left alone until the user asks, so turning it on never uploads years of recordings. A file is known by
the SHA-256 of its bytes, and stays known after its meeting is deleted.

**One import pipeline.** `importer.rs` serves the Import button and the inbox. It can run again for
the same meeting and never converts or transcribes twice.

## Phase 5 decisions

**The SDK audit picked Path A: Apple `SpeechAnalyzer` / `SpeechTranscriber`.** Audited on a
macOS `27.2.1` (`26B131`) host with the `MacOSX27.2` SDK
(`/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk`) and Apple Swift `6.4.2`.
`Speech.framework` exports `SpeechAnalyzer`, `SpeechTranscriber`, `AssetInventory`,
`AnalysisContext` and `AnalyzerInput`. A live runtime probe reported
`SpeechTranscriber.isAvailable = true`, 45 supported locales and 9 English locales already
installed (`en_AU` through `en_ZA`). Path A adds zero bundled model weights, zero new Rust
crates and zero new npm packages. Whisper stays the default local engine; Apple Speech is an
opt-in Local-Only engine (`local_stt_engine = "apple_speech"`).

**The Swift bridge is weak-linked and reports availability honestly.** `src-tauri/build.rs`
compiles `swift/SpeechAnalyzerBridge.swift` with
`swiftc -emit-object -parse-as-library -O -target <arch>-apple-macosx14.2 -sdk <sdk>`, archives
it as `libspeech_analyzer_bridge.a`, and links it with `-Wl,-weak_framework,Speech`. The Swift
file is guarded by `#if canImport(Speech)` and `if #available(macOS 26.0, *)`. On
macOS 14.2–25.x the app launches cleanly and the C entry point
`ai_notetaker_speech_analyzer_status` returns `2` (`requires_macos26`). Its return codes are
`0` ready (available and locale installed, checked via `SpeechTranscriber.installedLocales`
then `AssetInventory.status`), `1` asset required (`.supported` or `.downloading`), `2`
requires macOS 26, and `3` unavailable (no Speech import, `isAvailable == false`, or an
unsupported locale). A null or empty language uses `Locale.current`.

**Diagnostics redact paths and never carry meeting content.** The health report exposes
permission states, default audio device names, vault/inbox status with redacted paths, MCP
install-location/translocation flags, privacy and local STT engine settings, installed model
ids, boolean secret-configured flags, SQLite integrity and schema version, and the Apple
Speech status. It never includes API keys, Keychain values, transcript or notes text, audio,
calendar events, webhook payloads or full filesystem paths. `export_redacted_diagnostics`
writes only that redacted report; nothing else leaves the app.

**Signing and the DMG preserve TCC grants.** Release packaging signs the `.app` with a stable
signing identity and the existing bundle identifier and entitlements
(`com.apple.security.device.audio-input`,
`com.apple.security.personal-information.calendars`), and builds the DMG from that already
signed bundle without re-signing it. A stable designated requirement is what lets macOS keep
microphone, system-audio and calendar permission grants across updates instead of treating
each build as a new app. Gatekeeper translocation of a quarantined app is also avoided by
running from the installed location; the health report surfaces translocation if it happens.

## Vault file format

```markdown
---
id: 0b9c…
title: Weekly sync
created_at: 2026-01-05T09:00:00Z
duration_sec: 1830
audio_path: /Users/…/Library/Caches/com.ainotetaker.desktop/audio/0b9c….m4a
audio_expires_at: 2026-01-19T09:30:30Z
status: ready
---

## My Notes

<!-- notetaker:raw:start -->
- ask about budget
<!-- notetaker:raw:end -->

## Enhanced Notes

<!-- notetaker:enhanced:start -->
- Budget is approved through Q2 [12:34]
<!-- notetaker:enhanced:end -->
```

The comment markers delimit the sections, so notes may contain any heading. The Enhanced
section is absent until notes are enhanced. Text a person adds outside the markers, and
unknown frontmatter keys, survive every save.

## Verified against official docs and installed sources (2026-12-23)

- Deepgram closes an idle `/v1/listen` socket after about 12 s without a frame (`NET-0001`).
  It asks for a KeepAlive **text** frame every 3 to 5 s.
- `keywords` is not available on Nova-3; `keyterm` replaces it.
- `diarize=true` is deprecated. Use `diarize_model=latest`. `v2` is rejected on streaming.
- macOS process taps need 14.2 or later. The system SQLite includes FTS5.
- Reading events needs `NSCalendarsFullAccessUsageDescription` and, under the hardened
  runtime, the `com.apple.security.personal-information.calendars` entitlement.
- Every occurrence of a repeating event has the same `eventIdentifier`.

## Footprint (Phase 6 complete, 2026-12-25)

| Measure | Wave 0 | Phase 1 | Phase 2 | Phase 3 | Phase 3.5 | Phase 4 | Phase 6 | Limit |
|---|---|---|---|---|---|---|---|---|
| `.app` bundle, as Tauri reports it | 3.66 MB | 5.58 MiB | 7.79 MiB | 9.02 MiB | 9.60 MiB | 9.96 MiB | 10.80 MiB | 12 MiB |
| JavaScript loaded at startup, gzipped | 68 kB | 123.16 kB | 136.55 kB | 148.28 kB | 100.03 kB | 104.71 kB | 105.80 kB | 115 kB |
| JavaScript loaded on demand, gzipped | — | — | — | — | 65.9 kB in 23 chunks | 74.6 kB in 25 chunks | 87.3 kB in 30 chunks | — |
| Frontend CSS, gzipped | — | 5.59 kB | 5.94 kB | 6.06 kB | 6.36 kB | 6.48 kB | 6.70 kB | — |
| Idle memory, app process | 29 MB | 26 MB | 28 MB | 29 MB | 27 MB | 30 MB | 32 MB | 25 to 40 MB |
| Idle memory, WebKit processes | 45 MB | 59.5 MB | 51.5 MB (35 + 11 + 5.5) | 57.7 MB (37 + 14 + 6.7) | 47.5 MB (31 + 11 + 5.5) | 73.9 MB (51 + 17 + 5.9) | 61.5 MB (39 + 16 + 6.5) | — |
| Whisper Base helper, while in use | — | — | 102 to 149 MB | unchanged | unchanged | unchanged | not re-measured | — |
| Voice helper, while in use | — | — | 25 MB | unchanged | unchanged | unchanged | not re-measured | — |
| MCP server (`--mcp-stdio`), peak while a client uses it | — | — | — | 13 MB | 13 MB | 13 MB | not re-measured | — |
| Memory left by any helper after it stops | — | — | 0 MB | 0 MB | 0 MB | 0 MB | 0 MB (app/WebKit/MCP) | 0 MB |
| Crates in `Cargo.lock` | — | 449 | 464 | 479 | 498 | 498 | 498 | — |

Phase 6 added zero crates (`498` unchanged from Phase 3.5/4) and zero npm packages; `.app` grew
0.84 MiB (9.96 → 10.80 MiB) and startup JS grew 1.09 kB gzip (104.71 → 105.80 kB; `gzip -9`
is 104,573 bytes). The lazy `CommandPalette` (7.83 kB / 3.19 kB gzip), `CommitmentsHub`
(9.40 kB / 2.93 kB gzip) and `citations` (103.07 kB / 35.05 kB gzip) chunks load on demand, so
the entry chunk has no `DOMPurify` or `marked` library code. Idle footprint stays inside the
25–40 MB target (31–32 MB across two runs; `ps` RSS 96.8 MiB), and WebKit's 61.5 MB total is
39 MB WebContent + 16 MB GPU + 6.5 MB Networking; all exit within 2 s of quitting the app.

Phase 4 added zero crates (`498` unchanged from Phase 3.5) and zero npm packages; `.app` grew
0.36 MiB (9.60 → 9.96 MiB) and startup JS grew 4.68 kB gzip (100.03 → 104.71 kB).

Phase 3 added `rmcp` (the 15 new crates, about 0.8 MB) and no npm package. The MCP server runs
only while an MCP client keeps it open; the app itself never starts it except for "Test MCP
server".

Phase 3.5 added about 0.6 MiB: the menu bar item, the watcher, the shortcut and the Markdown
parser. Its largest on-demand chunk, `marked` with `dompurify`, is 34.12 kB and loads with Enhanced
notes, Recipes or Memory; every other one is under 4 kB.

Memory is the footprint Activity Monitor shows (`footprint -p <pid>`). `ps` reports about 100 MB
for the same idle app, because it counts system libraries that every app shares. macOS runs the
web view in separate processes, so the app process alone understates the total.

Most of the growth is whisper.cpp with its Metal shaders. No model weights are bundled, and no npm
package was added.

TLS uses rustls with aws-lc. `ring` would save 0.5 MB, but rustls deprecated it because it
has no post-quantum key exchange.

## Phase 6 decisions

**Schema v6 distinguishes voice memos from meetings.** `migrations/0006_phase6_voice_memos.sql`
adds `meetings.kind` (`'meeting'` by default, checked against `'meeting'` and `'voice_memo'`) so
existing rows stay full meetings. The Rust contract mirrors it as `MeetingKind`, and older IPC
JSON without `kind` reads as a meeting. A quick voice memo is still a meeting row and vault
`.md` file; only its capture mode and kind differ.

**Quick Voice Memos are microphone-only.** `CaptureMode::MicOnly` records only the `Me` track
(no system-audio tap), creates `meetings.kind = 'voice_memo'`, and defaults to
`Settings.voice_memo_space` (validated through `SpacePath::parse`, empty for the vault folder
itself). They share the normal transcript, notes and retention pipeline. Full meetings continue
to use `CaptureMode::Meeting`.

**The Commitments Hub is cross-meeting and lazy.** `list_commitments_hub` returns one page of
`CommitmentHubItem`s joined with their meeting's title, created time, Space, Local-Only flag and
audio presence, plus `total`, `open_count`, `done_count` and the distinct `owners` across the
matching scope. Filters cover status, Space, owner, text query, limit and offset. The UI loads
the hub on demand (Cmd+K command and its own view), never at startup; Local-Only meetings keep
their privacy treatment wherever their commitments appear.

**Voice Typing is strictly opt-in and Accessibility-isolated.** Voice Typing is off by default;
`voice_typing_hotkey` defaults to `None`, so nothing registers until the user enables it.
Status reads (`voice_typing_status`, `HealthReport.voice_typing`, diagnostics) use a no-prompt
Accessibility check (`AXIsProcessTrusted`, stubbed false in Cycle 0) and never show the macOS
Accessibility prompt. Only the explicit request command may prompt. With Accessibility granted,
recognized text is pasted into the frontmost app; without it, the app reports
`clipboard_fallback`, saves the existing pasteboard, writes the text, and restores the previous
contents. Voice Typing reuses the local STT engines (`voice_typing_engine` follows
`local_stt_engine` when null) and emits `voice-typing-status` events (`disabled`, `idle`,
`listening`, `transcribing`) with `pasted`, `clipboard_fallback` and an optional message.

**Cmd+K is a lazy Command Palette.** The palette is a separate on-demand frontend chunk so the
startup entry keeps its 115 kB gzip budget. It reuses existing IPC commands for navigation,
search, meeting actions and new Phase 6 actions rather than adding startup work.
