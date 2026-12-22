# Phase 2, worker 1: offline-stt

**You own:** `src-tauri/src/stt/whisper.rs`, `src-tauri/src/stt/models.rs`,
`src-tauri/src/privacy.rs`. Nothing else, including the rest of `stt/`.

## Privacy guard (`privacy.rs`)

- `check_cloud_stt`: `CloudBlocked` in Local-Only. No override exists.
- `check_llm` / `check_embeddings`: in `CloudFast` everything passes. In `LocalOnly`, a
  request passes only when it stays on this Mac, or (`check_llm` only) `allow_cloud` is set.
- "Stays on this Mac" means the address that will really be used is loopback **and** the
  model runs there. Work out the address the way the client does, including its default when
  `base_url` is `None` (read `llm/client.rs`). Compare the parsed host, never a string
  prefix: `http://localhost.evil.com`, `http://127.0.0.1@evil.com` and `http://10.0.0.5` are
  not local. `localhost`, `127.0.0.0/8` and `[::1]` are. Use `reqwest::Url`.
- Ollama forwards cloud models to its own servers through the local port, so a model whose
  tag is `cloud` or ends in `-cloud` is not local, whatever the address.
- Anything that does not parse is refused. Messages say what was blocked and what to do.

## Model manager (`models.rs`)

A static catalogue with these exact pinned values (all verified). URL form:
`https://huggingface.co/<repo>/resolve/<revision>/<path>`.

`ggerganov/whisper.cpp` at `5359861c739e955e79d9a303bcbc70fb988958b1` (MIT):

| `ModelId` | File | Bytes | SHA-256 |
|---|---|---|---|
| `WhisperBase` | `ggml-base-q5_1.bin` | 59707625 | `422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898` |
| `WhisperSmall` | `ggml-small-q5_1.bin` | 190085487 | `ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb` |
| `WhisperTurbo` | `ggml-large-v3-turbo-q5_0.bin` | 574041195 | `394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2` |

`VoiceEmbedding`: `FluidInference/speaker-diarization-coreml` at
`7eab74f3463c736418d0eb10296261ae581146c9`, folder `wespeaker_v2.mlmodelc/`. Credit
"WeSpeaker ResNet34 by the WeSpeaker and pyannote authors, CC-BY-4.0":

| File | Bytes | SHA-256 |
|---|---|---|
| `coremldata.bin` | 359 | `6feb2472a71fa9d8a84020c85206138a4f6261c565c9884bf518d59dd5838da7` |
| `metadata.json` | 2738 | `ddc4858b4051254098015cd0b97080149839d697faf7b036f933190e70b26758` |
| `model.mil` | 706900 | `2850f775d6ba659f01f616fed77ce6a45a25de3eb7e4bf3a4b07b658be4e13dd` |
| `analytics/coremldata.bin` | 243 | `d2b1fcde6121aea3ff0e14c1dc50d09dacb0314a2e89156353c31804230a422f` |
| `weights/weight.bin` | 7243904 | `34004f6798d35cad7071e2fdc67e63faaa782f53697e1cb49bcb452cf81ae151` |

- Stream to a temporary path inside `dir`, hashing as it arrives (`aws_lc_rs::digest`). Never
  hold a file in memory. Stop as soon as more bytes arrive than expected.
- Install by renaming one finished file or folder into place, so a crash never leaves a
  model that looks installed. Remove leftovers from a crash when the next download starts.
- `installed_path` must be cheap: it runs on every recording start. Files are verified at
  install, so a check of name and size is enough here. Do not hash 574 MB each time.
- One download per model at a time (`Busy`). `cancel` ends it promptly and is not reported as
  a failure: final progress event with `NotInstalled` and no message, and `download` returns
  `Ok`. Dropping the future also cleans up.
- `list()` shows a running download's progress. `delete` during a download is `Busy`.
- A download reveals nothing about the user: send no custom headers. It is allowed in
  Local-Only mode, because it is started by hand and sends no meeting data.
- `list` includes a plain description of each model's speed and quality trade-off.

## Whisper (`whisper.rs`)

**Helper side.** `helper_handler` gets JSON (your own request type) and up to 60 s of 16 kHz
mono `f32`. Load the model once per path, keep it, and return segments with times relative to
the clip. Use `whisper_rs::install_logging_hooks()` so nothing prints to stdout, which is the
protocol pipe. Use the GPU, and fall back to CPU if loading with it fails. Greedy sampling,
`set_no_context(true)`, language auto-detect. Set all `print_*` to false. Timestamps are in
10 ms units.
Whisper invents text for silence and noise ("Thank you.", "[BLANK_AUDIO]"). Drop bracketed
sound tags and segments that Whisper itself scores as probably not speech. Do not keep a list
of banned phrases.

**App side, live.** Frames are already silence-gated 16 kHz `i16` with meeting time in
`start_ms`, so a jump between one frame's end and the next one's `start_ms` means a pause.
- Cut an utterance at a pause of about 500 ms, or at the quietest recent point once it
  nears 28 s. The gate stops sending in silence, so also close an utterance when no frame has
  arrived for about 800 ms. Skip clips under about 300 ms.
- Keep draining `frames` while a clip is transcribed. If you stop, audio is dropped. Clips
  wait in a bounded queue (about 5 minutes of audio per track). When it is full, drop the
  oldest clip and report it once with an `SttStatusEvent`; never grow.
- `ModelHelper::call` blocks: run it in `spawn_blocking`. Both tracks share one helper and it
  serves one call at a time, so other work may be ahead of you.
- Map helper times back to meeting time. Clamp to the clip. Label `Me` on the `me` track,
  `Others` on the other, all final. Another part of the app separates the voices later.
- Status: `Connecting`, then `Live` once the helper answers. A failed clip is reported and
  the next one is still tried; three failures in a row end the stream with an error.
- When `frames` closes, finish the queue and return.
- `api_key`, `model` and `diarize` in the request are ignored.

**App side, file** (`transcribe_file`). Use `audio::reader::RecordingReader` with
`Channel::Mix` in pieces of at most 30 s, cut at quiet points so no word is split. Constant
memory for a two-hour file. Track and label as `transcribe_file` in `deepgram.rs` does for an
undiarized file: `Track::Others`, `Others`.

## Tests

Privacy: every provider in both modes, override, and each hostile address above. Models,
against an HTTP server on `127.0.0.1` inside the test: success, wrong hash, too short, too
long, 404, cancel, second download, multi-file install, leftovers cleaned, delete. Make the
base URL injectable for tests only. Whisper, with the helper call behind a small trait or
closure: pause and length cuts, close on idle (paused Tokio time), order and mapping of times
across gaps, overflow drops the oldest and reports once, draining continues during a slow
call, flush on close, failure handling, file pieces. One `#[ignore]` test reads a model path
from `NOTETAKER_TEST_WHISPER_MODEL` and a WAV from `NOTETAKER_TEST_WHISPER_WAV` and calls the
handler directly.

**Checks:** `cargo test privacy`, `cargo test stt`, the ignored test if you were given the
files, `cargo clippy --all-targets`, `cargo fmt --check`.
