# Phase 3, worker 3: live-copilot-polish

**You own:** `src-tauri/src/copilot/` (`mod.rs`, `commands.rs`, and any files you add there),
`src-tauri/src/speakers/grouping.rs`, the threshold lines of `src-tauri/src/speakers/analyze.rs`,
and new tests in `src-tauri/src/speakers/tests.rs`. Nothing else.

**Read-only for you**, besides the table in `docs/ARCHITECTURE.md`: `contracts.rs` (co-pilot
types and limits, `VoiceStrictness::thresholds`), `session.rs` (already calls
`copilot::start`, `observe` and `stop`), `commands.rs` (already calls `copilot::prepare_agenda`
in `start_recording`), `lib.rs` (manages `CopilotHub`), `agenda.rs` (`Agenda::event`, whose
events carry `notes`), `storage/workflow_repo.rs` (the agenda and marker storage you call;
another worker writes it, so it returns `NotImplemented` in your worktree), `memory/`,
`storage/memory_repo.rs`. Tombstones for deleted commitments are not yours: they are storage.

Read "Phase 3 decisions" in `docs/ARCHITECTURE.md` first. Remove the `#[expect(dead_code)]`
lines in `copilot/mod.rs` as the code they cover comes into use.

## Voice strictness

- `grouping.rs`: the `SAME_VOICE` constant becomes a parameter of the functions that use it.
- `analyze.rs`: read `store.settings()` once per analysis and take
  `settings.voice_strictness.thresholds()` (Balanced when settings cannot be read). Use
  `same_voice` for grouping and `auto` and `suggest` in place of `VOICE_AUTO_THRESHOLD` and
  `VOICE_SUGGEST_THRESHOLD`. `VOICE_MIN_LEAD` and the other constants stay. Change nothing else
  in `analyze.rs`.
- Every existing speakers test must pass unchanged: Balanced is the Phase 2 behaviour.

## Agenda

- `agenda_from_notes(notes) -> Vec<String>`, pure. Strip simple HTML tags (calendar notes from
  Outlook often carry them). If any lines are bullets (`-`, `*`, `•`, `·`, `‣`), numbered (`1.`,
  `1)`) or checkboxes (`[ ]`, `[x]`), take only those, without the marker; otherwise take plain
  lines of at most 120 characters. Skip blank and separator lines, any line with a link
  (`http://`, `https://`, `www.`), and any line about joining the call: meeting id, passcode,
  password, PIN, dial-in, a phone number (seven or more digits), or a Zoom, Teams, Webex or Meet
  join line. Cut a long line at a word to `AGENDA_ITEM_MAX_CHARS`. Drop duplicates ignoring case.
  At most `AGENDA_SEED_MAX_ITEMS`. A note with nothing usable gives an empty list, never made-up
  items.
- `prepare_agenda(store, meeting_id, event)`: with an event, `claim_event_agenda`; if the
  meeting then has no items and the event has notes, `seed_agenda` for the meeting.
- Commands: text trimmed, 1 to `AGENDA_ITEM_MAX_CHARS`, else `InvalidInput`. `agenda_items` for an
  event with no items seeds them from the event's notes when `state.agenda.event(id)` knows it.
  `checked_at_ms`, when given, is 0 or more.

## Markers

`create_marker`: trimmed text 1 to 500 characters, `timestamp_ms` 0 or more, else `InvalidInput`.
Storage makes an `action` marker's commitment in the same transaction. After an action marker is
created, changed or deleted, emit `event::MEETING_INSIGHTS` (`MeetingInsights { meeting_id,
warning: None }`) so open commitment lists refresh. You may add an `AppHandle` parameter to these
commands for that.

## The live co-pilot

`start(app, store, meeting_id)` spawns one task and registers the `LiveCopilot` with
`app.state::<CopilotHub>()`; `stop` ends the task and unregisters it, only if it is still the one
registered. `observe` never blocks: a bounded channel (`try_send`), and when it is full the
segment is dropped for the co-pilot only (it is already stored). Ignore interim segments. Keep
the logic in plain types you can test without an `AppHandle`, and the glue that emits events thin.

Keep only a bounded window of recent final text (for example the last 40 segments). Read
`copilot_enabled` from settings at most every 10 s; while it is off, do no matching and no
recall, and emit nothing.

**Agenda suggestions.** For each final segment, compare its terms with the meeting's unchecked
items (reload the items from the store at most every 5 s). Terms: lowercase alphanumeric words of
3 characters or more, without stop words, with a light plural and `-ing`/`-ed` trim. Suggest an
item when it shares 2 or more terms with the segment, or its only term (5 characters or more)
appears. Each item is suggested at most once per recording. Emit `event::AGENDA_SUGGESTION`.

**Prior-context recall.** At most once every `COPILOT_RECALL_INTERVAL_SECS`, measured with an
injectable clock so tests are fast, and only when new final text arrived since the last run:

- Build a query from the window: up to 8 of its most frequent distinctive terms, stop words
  removed, each quoted for FTS5. Never pass raw text to `MATCH`.
- One query over `chunks_fts` joined to `meeting_chunks` and `meetings`, inside
  `store.with_conn` on a blocking thread: leave out the meeting being recorded, rank by `bm25`,
  and rank meetings sharing attendees (`meeting_attendees.identity`) with the current meeting
  higher. Fetch a bounded number of rows.
- At most `COPILOT_MAX_CARDS` cards from different meetings. Each quotes its chunk, cut at a word
  to about 280 characters, with `matched_terms`, `shared_attendees`, and a `MemoryCitation`
  (`start_ms` from the chunk, `has_audio` from the meeting).
- Emit `event::COPILOT_CONTEXT` only when the cards change, and keep the latest for the
  `copilot_context` command. A run that finds nothing leaves the cards shown. Nothing is
  generated; there is no network and no model.
- Local-Only meetings are included: this never leaves the Mac.

Memory and CPU stay flat however long the meeting runs.

## Tests

- `agenda_from_notes`: bullets, numbers, checkboxes, plain lines, HTML, links and dial-in lines
  skipped, long lines, duplicates, the cap, nothing usable.
- Matcher: suggests on overlap, not on stop words alone, once per item, never for checked items.
- Recall: at most 2 cards from different meetings, never the current meeting, the attendee boost
  changes the order, no run without new text, no run before 45 s, no run while disabled, an empty
  result keeps the cards, the window stays bounded after thousands of segments, and FTS syntax in
  the transcript (`"`, `*`, `NEAR`, `-`) cannot break the query. Use a real temporary `Store`:
  create meetings with notes and segments and call `memory::index_meeting` to fill `chunks_fts`.
- Voice presets: Balanced matches the Phase 2 results; a pair at about 0.70 is one voice under
  Balanced and Relaxed but two under Strict; a 0.80 match is named automatically under Balanced
  and only suggested under Strict; a 0.60 match is suggested under Relaxed and unknown under
  Balanced.
- Agenda seeding and claiming, markers and their commitments: write them now and mark them
  `#[ignore = "needs phase3-storage"]`.

**Checks:** `cargo test copilot`, `cargo test speakers`, `cargo test` (all),
`cargo clippy --all-targets`, `cargo fmt --check`.
