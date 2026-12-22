# Worker 2: macos-audio

**You own:** `src-tauri/src/audio/`, `src-tauri/Info.plist`, and the feature lists of the
`objc2-core-audio`, `objc2-core-audio-types`, `objc2-audio-toolbox` and
`objc2-av-foundation` lines in `src-tauri/Cargo.toml` (feature lists only).

Implement the `audio` module as documented on its signatures. Target macOS 14.2 and later.

**Sources**
- `me`: the default input device through a HAL IOProc.
- `others`: a Core Audio process tap. Create a private, unmuted global stereo
  `CATapDescription`, excluding this app's own process object, then
  `AudioHardwareCreateProcessTap`, then a private aggregate device holding the tap with
  drift compensation, then an IOProc on it. No virtual audio driver.
- Read each source's real format; never assume 48 kHz, stereo or interleaved.
- Check every `OSStatus` and include the call name and code in the `AppError`.
- Tear down in reverse order on `stop`, on `Drop`, and on every early return in `start`.
  A leaked tap or aggregate device outlives the capture.
- When the default input or output device changes, rebuild that track, emit
  `DeviceChanged`, and keep recording. AirPods connecting mid-meeting is the normal case.

**Real-time rules.** Inside an IOProc: no allocation, locks, logging, Objective-C messages
or channel sends. Copy samples and the host timestamp into a pre-allocated `ringbuf` and
return. If it is full, bump an atomic counter.

**Worker thread** (one, waking about every 20 ms)
- Resample to the recording format, and to 16 kHz mono `i16` for transcription, with
  `AudioConverter`, whose state persists across calls.
- Align both tracks to one meeting clock from host time. **The recording's timeline must
  equal meeting time**, because replay seeks by it: write silence for gaps, and correct
  drift between the two clocks so error stays under 50 ms after two hours.
- Write stereo AAC `.m4a` (left `me`, right `others`, about 64 kbps) with `ExtAudioFile`.
  The file must be finalized on `stop` and on `Drop`, or it cannot be played.
- Gate silence per track: energy threshold over an adaptive noise floor, about 300 ms of
  pre-roll so word starts survive, about 800 ms of hangover. Digital silence is always
  gated. Send 100 ms frames with `try_send`; `start_ms` is the meeting time of the first
  sample. Gating affects transcription frames only, never the recording.
- Report both peaks every `LEVEL_EVENT_INTERVAL_MS`, from this thread.
- Aggregate dropped frames into at most one `FramesDropped` warning every 10 s.
- Never record silence unnoticed. Warn `NoSignal` when the microphone delivers only exact
  zeros for 3 s, or system audio only exact zeros for 10 s while the output device is
  running. Warn once per episode.

**Permissions**
- Microphone: `AVCaptureDevice` authorization status and request.
- System audio has no public query. Load `TCCAccessPreflight` and `TCCAccessRequest` from
  the private TCC framework with `dlopen`/`dlsym` for `kTCCServiceAudioCapture`. If either
  symbol is missing, report `Unknown`; never crash and never claim `Granted`.
- `open_privacy_settings` runs `/usr/bin/open` with a fixed `x-apple.systempreferences:`
  URL per pane. System audio is under Screen & System Audio Recording.

Keep `unsafe` in small functions with a `// SAFETY:` note, and keep the logic (clock
alignment, gating, metering, interleaving) in plain safe code that tests can drive.

**Tests:** ring buffer stays bounded and counts overflow; meter cadence and peak reset;
gate opens, holds, closes, includes pre-roll, and ignores digital silence; `start_ms` after
a gated gap; gap filling and drift correction over a simulated two hours; mono, stereo,
interleaved and planar input; `NoSignal` raised once per episode; encoding a synthetic tone
to a temporary `.m4a` and reopening it to confirm duration, two channels and that left and
right stay separate. Put anything needing real devices or permission prompts behind
`#[ignore]`, and do not trigger a permission prompt yourself.

**Checks:** `cargo test audio`, `cargo clippy --all-targets`, `cargo fmt --check`.
