# W2 audio: speaker bleed, glossary, language, transcribing again, and who wrote what

Read `docs/swarm/COMMON.md` first, then `docs/swarm/phase4/PLAN.md` ("Part 2" and the "Stage 0b"
table, rows 4, 7, 8, 12, 13), `docs/ARCHITECTURE.md` ("Phase 4 decisions"), and the stubs you fill in.

## Scope

You own `src-tauri/src/audio/`, `src-tauri/src/stt/`, `src-tauri/src/llm/`,
`src-tauri/src/retranscribe.rs`, `src-tauri/src/storage/glossary_repo.rs` and
`src-tauri/src/storage/transcript_repo.rs`. You may use `storage/db.rs::insert_segments_tx`,
`storage/memory_repo.rs::replace_meeting_chunks_tx`, `memory/chunk.rs` (make an item `pub(crate)`
if you must, and report it) and `importer::OpenedStt`. Everything else is read-only.

## 1. The speaker-bleed gate (`audio/dsp.rs`, wired in `audio/mod.rs`)

On a call without headphones the microphone hears the speakers, and the others' words appear as
`Me`. `BleedGate` lowers the microphone's samples **for speech recognition only** when they are only
that echo. The recording and the level meter always get the untouched microphone.

- Pure, on 16 kHz mono `i16`, in 10 ms blocks on the shared meeting timeline. Both tracks'
  samples enter with their sample position, so gaps and rebuilds cannot shift one against the other.
- Echo reaches the microphone after the process tap has the audio. Compare a microphone block with the
  loudest `Others` RMS in a lag window before it (default 10 to 120 ms).
- Predicted echo = that RMS × a learnt coupling. Learn only while `Others` is active and the
  microphone moves with it; fall fast, rise slowly, with a ceiling. Coupling can exceed 1.0 (tap
  level is before the volume control). Reset it when either device changes (`on_device_rebuilt`).
- Suppress when `Others` is active and the microphone does not exceed the predicted echo by a
  margin. Open at once on excess, with a short look-back so a first syllable is not cut. Close only
  after a sustained stretch of echo. The gain moves on a ramp: no clicks. Double-talk stays open:
  when in doubt, keep the user's words.
- Waiting: a microphone block needs `Others` only up to 10 ms before it. If those samples are
  not there yet, it waits at most 60 ms, then `Others` counts as silent. When the other track sends
  nothing at all (the tap is quiet while nothing plays) do not wait again and again: known-silent
  means pass at once.
- `advance_silence` jumps `SilenceGate`'s timeline. Samples waiting in the bleed gate must leave
  before any jump, padding, device rebuild and at the end, so that every frame keeps its true
  `start_ms`. This is the invariant to test hardest.
- `CaptureConfig.echo_suppression` is an `Arc<AtomicBool>`, read per block. Off, or `Others`
  silent: samples pass bit for bit, with no added delay when off. Switching mid-recording takes
  effect at once and loses nothing.
- No allocation per block after construction, no locks, all parameters in one `BleedGateConfig` with
  documented defaults.
- Tests with synthetic PCM made in the test: pure echo at several lags, levels and with a small echo
  tail (suppressed by at least 20 dB after convergence); solo `Me` (bit exact); double-talk with
  the user 6 dB above the echo (kept); a quiet user while `Others` is silent (kept); coupling after a
  device change; a short word right after an echo stretch (its first 50 ms kept); switching on
  and off; `Others` missing, late, or with a gap; every sample out exactly once and in order with
  true positions. Give each number from the tests in your report.
- An offline form for finished stereo recordings (`transcribe_file` with `MeOthers` and
  `echo_suppression`), reading both channels in step, in constant memory.

## 2. Glossary (`storage/glossary_repo.rs`, `stt/glossary.rs`)

- CRUD as in the stubs: trim, 1 to 60 characters, no control characters or line breaks, hint at
  most 120, unique without case, at most `GLOSSARY_MAX_TERMS`, sorted without case. `stt_hints` orders
  terms newest first, so what was just added fits the providers' limits.
- Deepgram: one `keyterm` parameter per term, percent-encoded with a real encoder (terms can hold
  `&`, `#`, `+`, spaces and emoji), at most 50 terms and 2,000 encoded characters; a term that does not
  fit is skipped, never cut. Only for `nova-3` and `flux` models: older ones reject the parameter.
  **Never** `keywords`: an existing test asserts that, keep it.
- Whisper: `FullParams::set_initial_prompt` with a short natural sentence listing the terms, at
  most 600 characters (the model keeps only about 224 tokens), through the helper's JSON request. A
  prompt containing NUL must not reach it. On audio without speech Whisper can return the prompt
  itself: drop a segment that only repeats prompt terms and has a doubtful score (look at what the
  bindings expose and how `whisper.rs` filters today).
- Language models: `llm::prompt::grounding` gets a short `## Terminology` block (`- term: hint`)
  between the raw notes and the transcript, only when there are terms, with an instruction in the
  system prompt to use these spellings and never to mention the list. Hints are user text inside a
  prompt: one line each. It serves enhancement and recipes. Terms never appear in logs or errors.

## 3. Language (`stt/`)

`SttHints.language`: `Some(code)` → Deepgram `language=<code>`, Whisper `set_language`. `None` →
Deepgram live `language=multi`, Deepgram files `detect_language=true`, Whisper auto-detect. An
unknown code is `InvalidInput`. Deepgram's docs (checked 2026-12-24): without `language` it assumes
English; `detect_language` works for files only; `keyterm` works with `multi`.

## 4. Transcribing again (`retranscribe.rs`, `storage/transcript_repo.rs`)

- Checks in this order: the meeting exists; `ensure_not_recording`; the audio path is set, not
  expired, and the file is there (`NotFound` with a clear message); `privacy::check_retranscribe` with
  the app's mode and the meeting's `local_only`; the language; no other run going
  (`state.retranscribing`, set for the whole run and always cleared, also on error); and for a local engine
  nothing recording at all, because Whisper is shared (`Busy`). The privacy check comes before a
  key is read or a provider built.
- A local engine uses `state.models.installed_path(model)`; `VoiceEmbedding` is `InvalidInput`. A
  cloud model name is letters, digits, `-` and `.` only.
- `import-progress` events: `Transcribing`, then `Done` or `Failed` with a message.
- `layout = meeting.audio_layout`. `MeOthers`: Deepgram with `multichannel=true&utterances=true`;
  channel 0 is `Me`, channel 1 is `Others`; the docs do not say whether `diarize_model` works together
  with it, so send it but cope with no `speaker`, and then label the right side `Others`. Whisper:
  each channel on its own, `Channel::Me` through the bleed gate when `echo_suppression` is on, merged
  by `start_ms`. `Mixed` stays as it is today.
- No segments with text: an error, nothing changes. Otherwise, under `state.insights.lock()`, one
  transaction (`replace_transcript`): delete and insert segments, rebuild the memory chunks from the
  new transcript and the current notes, delete `meeting_speakers` and what hangs on them for this
  meeting. FTS follows by trigger: verify that. Raw notes, anchors, enhanced notes, their
  provenance, commitments, markers, agenda and recipe outputs stay byte for byte. Status becomes
  `Ready` when it was `Failed`. Then `store.sync_people(id)`, release the lock, and
  `insights::process_meeting`.
- Tests: every check above, a Local-Only meeting with a cloud engine under both modes and with no
  request leaving (a local test server that must see nothing), a failure in the middle of the
  transaction leaves everything as it was, old words no longer found by search and new ones found.

## 5. Who wrote what (`llm/provenance.rs`, `storage/transcript_repo.rs`)

- The enhancement prompt (not recipes) asks the model to put `{me}` at the start of the text of each line
  that keeps one of the user's raw notes. `parse_enhanced` runs `validate_response`, then takes every mark
  out: after list marks, checkboxes, heading marks, quote marks and table bars, repeated, in any case.
  Text inside code fences and inline code is never changed. No `{me}` that the model used as a
  mark may reach the file, search, MCP, a webhook or the clipboard.
- A line is the user's only when it is marked **and** shares enough words with one raw-note line (at
  least half of that raw line's words of three letters or more, ignoring case and `[MM:SS]`); for a
  raw line without such words, equal text. Headings, blank lines, dividers and table rules are neutral.
- Stored as `UserLine(normalized text, occurrence)`; normalized: no citation, no Markdown marks,
  single spaces, lower case. `line_origins` gives one entry per `str::lines()` of the enhanced
  notes, or none when there is no row. A line edited in another app is then no longer matched and
  counts as `Ai`: acceptable, never the other way round.
- `save_enhanced` writes the row in the same step as the index; `save_enhanced_notes` (used by
  tests) removes it.
- Tests: marks in lists, nested lists, checkboxes, tables, headings, quotes, code; a false mark; a
  repeated line; Unicode; notes without any raw notes; an edit above the line.

## Checks

`cargo fmt --check`, `cargo clippy --all-targets` (no warnings), `cargo test`, all in `src-tauri`
with `CARGO_BUILD_JOBS=2`. Then report as `COMMON.md` says, including what needs real speakers, a real
key or a real call.
