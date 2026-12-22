# Worker 3: stt-import

**You own:** `src-tauri/src/stt/` and `src-tauri/src/secrets.rs`.

**Deepgram live** (`SttProvider::stream`)
- `wss://api.deepgram.com/v1/listen` with `model` from the request, `encoding=linear16`,
  `sample_rate=16000`, `channels=1`, `interim_results=true`, `smart_format=true`,
  `endpointing=300`, and `diarize_model=latest` only when `diarize` is set. Header
  `Authorization: Token <key>`.
- Never send `keywords` (Nova-3 rejects it) or the deprecated `diarize`. If term boosting is
  ever added it is `keyterm`; do not add it now.
- Audio goes out as binary frames, `i16` little-endian.
- **KeepAlive:** frames stop whenever the speaker is silent. After 4 s without sending
  anything, send the **text** frame `{"type":"KeepAlive"}`, and repeat every 4 s until audio
  resumes. Deepgram closes the socket after about 12 s without one.
- **Timestamps:** Deepgram counts only the audio it received, so its times run behind
  meeting time after every silent gap. Keep a map from stream position to meeting time
  built from each frame's `start_ms`, convert every word time through it, and prune entries
  once a final result passes them so it stays bounded.
- Emit one interim segment per result and split finals by speaker using word-level
  `speaker`. Prefer `punctuated_word`. Labels: `Me` on the `me` track; `Speaker N`, 1-based,
  when diarized; otherwise `Others`. Skip empty transcripts.
- When `frames` closes, send `{"type":"CloseStream"}`, deliver the remaining finals, and
  return. Bound that wait.
- Reconnect after a dropped connection with capped, jittered backoff, emitting
  `Reconnecting` then `Live`. A new connection restarts stream time at zero, so the map
  restarts too. Do not retry a rejected key or a bad request: fail with a message that says
  what to do.

**Deepgram file** (`transcribe_file`): `POST https://api.deepgram.com/v1/listen` with
`smart_format=true`, `utterances=true`, `diarize_model=latest`. Stream the file from disk as
the body; never read it whole. One segment per utterance.

**Import** (`convert_to_m4a`): `AVURLAsset` plus `AVAssetExportSession` with the Apple M4A
preset, which covers MP3, MP4, M4A and WAV and drops video. Remove a partial output on
failure or cancellation. A file without audio, or one macOS cannot read, is `InvalidInput`.

**Keychain** (`secrets.rs`): `security-framework` generic passwords, service
`com.ainotetaker.desktop`, one account per `SecretId`. "Not found" is `Ok(None)`. No file
fallback. `status()` must not log or return key material.

Map HTTP and socket failures to `AppError` variants with a next step in the message, and
never include the key or a full request in one. Make the endpoint injectable so tests can
use a local server; the public `provider()` always uses the real one.

**Tests**, against a WebSocket or HTTP server on `127.0.0.1` inside the test: exact query
parameters and header, with `keywords` and `diarize` absent; KeepAlive sent as text during
silence and not while audio flows (use paused Tokio time where possible); timestamp mapping
across several gaps and across a reconnect; map stays bounded; speaker splitting; interim
versus final; `CloseStream` flush; 401 and 400 do not retry; batch response parsing;
malformed JSON does not panic. For conversion, create WAV, M4A and MP4 inputs at test time
with macOS's own `afconvert`; macOS cannot encode MP3, so build a few valid silent MPEG
frames in the test. Put Keychain access behind `#[ignore]` with a unique service name and
cleanup.

**Checks:** `cargo test stt`, `cargo test secrets`, `cargo clippy --all-targets`,
`cargo fmt --check`.
