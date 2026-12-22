# Phase 2, worker 3: voiceprints

> Changed in review: pairwise comparison and average linkage rejected most real speakers, and
> cutting out time when `me` talks was not needed. See "Voices are compared as groups" in
> `docs/ARCHITECTURE.md`.

**You own:** `src-tauri/src/speakers/`. Nothing else. Split it into files as you like.

A wrong name on someone's words is worse than no name. When in doubt, leave it unknown.

## Voice model (helper side)

- `helper_handler` gets JSON (your own request type) and up to 60 s of 16 kHz mono `f32`, and
  returns a unit-length embedding of 256 `f32`, little-endian. Load once per path and keep it.
- Core ML through `objc2-core-ml`. The path is a compiled `.mlmodelc` folder, so load it
  directly. Inputs: `waveform` `[3, 160000]` and `mask` `[3, 589]`, both `f32`. Output:
  `embedding` `[3, 256]`; use row 0. Put the clip in row 0 and leave rows 1 and 2 zero. Compute
  units: CPU and Neural Engine. Respect the output array's strides and data type.
- **Clips shorter than 10 s must be repeated until they fill the window, with `mask` row 0 all
  ones.** Measured: padding with zeros matched the wrong person at 0.93. For longer clips,
  embed 10 s windows and average, then normalise.
- Reject NaN and a zero vector. Print nothing to stdout; it is the protocol pipe.

## `analyze_meeting`

- Read audio with `audio::reader::RecordingReader`. Use `Channel::Others` when the meeting has
  any `me` segment. Otherwise it is an import: use `Channel::Mix`. With no audio on disk,
  return `Ok` and change nothing.
- **Diarized transcript** (labels `Speaker N`): embed each label's longest clear segments, up
  to about 60 s of speech, skipping segments under 1 s and stretches where `me` also talks.
  Deepgram can reuse a number for another person after a reconnect, so compare a label's
  segments with each other. If they do not agree, store no embedding and leave it `Unknown`.
- **Undiarized transcript** (all `Others`): group segments by voice with average-linkage
  clustering on cosine, then relabel them `Speaker 1..N` by first appearance. Segments too
  short to judge join the neighbour closest in time only when that is clear, else stay
  `Others`. One voice becomes `Speaker 1`. Bound the work for long meetings: clustering must
  not be cubic in the number of segments. Do nothing if a person has already named a label.
  The stored transcript text and times never change.
- Compare each label with every stored voiceprint of the same `embedding_model`. A person's
  score is their best voiceprint. Use the constants in `contracts.rs`:
  `Auto` needs `VOICE_AUTO_THRESHOLD` **and** a lead of `VOICE_MIN_LEAD` over the next person;
  at least `VOICE_SUGGEST_THRESHOLD` is `Suggested`; else `Unknown`. Under `VOICE_MIN_MATCH_MS`
  of speech is never compared.
- One person cannot be two automatic labels in a meeting by accident: when two labels match
  the same person, only the better one is `Auto`, the other `Suggested`.
- Rows a person `Confirmed` or `Dismissed` keep their state and name. Running it twice gives
  the same result.
- An automatic match never creates a voiceprint. That would let one mistake teach the next.
- Store each label's embedding and speech time in `meeting_speakers`, so someone can still be
  named after the audio is purged.

## Store methods

Follow the doc comments in the stub. In addition:
- `assign_speaker` stores a voiceprint only with an embedding and `VOICE_MIN_ENROLL_MS` of
  speech. Assigning again replaces the one this meeting gave through that label. Keep at most
  10 per person, dropping the oldest. A label not in the transcript is `NotFound`. A new name
  is trimmed; blank is `InvalidInput`. The `Me` label cannot be assigned.
- `clear_speaker` and `delete_speaker` leave rows as `unknown` with no `speaker_id`. The
  foreign key alone only clears the id, which would leave "confirmed" with nobody.
- `merge_speakers`: merging someone into themselves is `InvalidInput`.
- `list_speakers` counts voiceprints and distinct meetings (`auto` or `confirmed`).
- Each change is one transaction. Then call `sync_people` for every affected meeting, outside
  `with_conn`. A missing note file must not undo a database change: finish the others, then
  return the error.
- Never log embeddings or names.

## Tests

Put the model call behind a small trait or closure and use fixed vectors. Threshold edges on
both sides of each constant, lead rule, two labels for one person, too little speech,
incoherent label, clustering of `Others` into the right groups, long-meeting bound, idempotence,
confirmed and dismissed left alone, no voiceprint from an automatic match. Every store method,
including merge moving voiceprints and meetings, delete resetting state, the 10-per-person
limit, and the names in the note's frontmatter. Tiling of short clips. One `#[ignore]` test
reads a model folder from `NOTETAKER_TEST_VOICE_MODEL` and WAV files from
`NOTETAKER_TEST_VOICES`, calls the handler directly, and checks that the same voice scores
above different ones.

**Checks:** `cargo test speakers`, the ignored test if you were given the files,
`cargo clippy --all-targets`, `cargo fmt --check`.
