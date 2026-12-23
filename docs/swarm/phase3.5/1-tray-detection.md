# W1 tray-detection: the menu bar item, meeting detection and the global shortcut

Read `docs/swarm/COMMON.md` first, then `docs/swarm/phase3.5/PLAN.md` (including the Stage 0b
table), `docs/ARCHITECTURE.md` ("Phase 3.5 decisions"), and the stubs you fill in.

## Scope

You own `src-tauri/src/tray/` and `src-tauri/src/detect/`, and nothing else. Add files there
freely. Keep every public signature in `tray/mod.rs`, `detect/mod.rs` and `detect/commands.rs`
exactly as it is.

Read-only, and what you use from them:
- `src-tauri/src/contracts.rs`: `HotkeyPreset`, `MeetingDetection`, `DetectionCleared`,
  `DetectionClearReason`, `DETECTION_SUSTAIN_MS`, `DETECTION_GAP_MS`, `DETECTION_COOLDOWN_MS`,
  `DETECTION_SNOOZE_MS`, `DETECTION_EVENT_LEAD_MS`, `TRAY_START_LEAD_MS`, `Settings`
  (`tray_enabled`, `privacy_mode`, `global_hotkey`), `PrivacyMode`, `CalendarEvent`,
  `event::{MEETING_DETECTED, MEETING_DETECTION_CLEARED}`.
- `src-tauri/src/commands.rs`: `AppState` (`store`, `session`, `agenda`),
  `recording_from_outside(app, OutsideRequest)`, `OutsideRequest::{Start { event_id }, Stop,
  Toggle}`. Start and stop only ever go through `recording_from_outside`. Its `#[allow(dead_code)]`
  goes away when the architect merges you; leave it.
- `src-tauri/src/agenda.rs`: `state.agenda.events_snapshot()`.
- `src-tauri/src/session.rs`: `Session::state()` gives `RecordingState { meeting_id, elapsed_ms }`.
- `src-tauri/src/lib.rs` shows when your functions are called: `install` and `start` once in
  `setup` (main thread), `apply_settings` after every save, `tray::refresh` from
  `commands.rs` and `agenda.rs`, `detect::recording_started` before capture starts,
  `recording_stopped` as a stop begins, `shutdown` from `RunEvent::Exit` (main thread).
- `src-tauri/icons/tray/idle.png`, `recording.png`: 36 px template images.
- `src-tauri/src/audio/hal.rs` shows how this codebase reads Core Audio properties. Do not use or
  change `audio/`; write your own small reads in `detect/`.

## The menu bar item (`tray/`)

- `install`: when `settings.tray_enabled`, build it with `tauri::tray::TrayIconBuilder`:
  `icon_templated(tauri::include_image!(...))` (never the deprecated `icon_as_template`), a
  tooltip "AI Notetaker", `show_menu_on_left_click(true)`, and the menu below. Register the shortcut
  when `settings.global_hotkey` is set (you are on the main thread here: call the inner function
  directly). An error from either is returned; the app runs on without them.
- The menu, top to bottom. Build it from a pure function over a small state struct so it can be
  tested without macOS:
  1. While a detection prompt is open: a disabled line `Meeting detected: <event title, else app
     name, else "microphone in use">`, then `Start Recording` (against the matched event when
     there is one), `Snooze 30 Minutes`, `Dismiss`, a separator.
  2. `Start Recording` or `Stop Recording`.
  3. The next calendar event that has not ended: `<title> at <local HH:MM>`, enabled only when it
     starts within `TRAY_START_LEAD_MS` (or is in progress) and nothing is recording; a click
     starts recording against it. Leave the line out when there is no event or no calendar access.
  4. A disabled line: `Privacy: Cloud (Fast)` or `Privacy: Local-Only`.
  5. Separator, `Show Window` or `Hide Window` (by the main window's visibility), separator,
     `Quit AI Notetaker` (`app.exit(0)`: the exit handler finalizes a recording).
- Recording: the recording image, and the elapsed time as the item's title (`12:34`, `1:02:03`
  past an hour), updated once a second by a timer that exists only while recording. Idle: the
  idle image, no title.
- `refresh` rebuilds the menu and title from current state. It must be cheap and never block: it
  is called from async tasks. Doing the work on the main thread via `app.run_on_main_thread` is
  fine; waiting for it is not.
- `apply_settings`: create or remove the item for `tray_enabled`, then refresh.
- `shutdown`: unregister the shortcut and remove the item. Runs on the main thread.
- Show Window: `show()` then `set_focus()`; the user asked for it. Hide Window: `hide()`.
- Never show, focus or activate the window for any other reason.

## The global shortcut (`tray/`)

- `global-hotkey` 0.11 (`$CARGO_HOME/registry/src/*/global-hotkey-0.11.0`). Create the
  `GlobalHotKeyManager` lazily, on the main thread, and register, unregister and drop it there.
  `set_hotkey` is called from async commands: run the work with `app.run_on_main_thread` and wait
  for its result on a `std::sync::mpsc` channel. If it is already on the main thread
  (`objc2::MainThreadMarker::new().is_some()`), run inline instead, or it deadlocks.
- Presets: `CtrlOptionR` = Control+Option+R, `CtrlOptionCmdR` = Control+Option+Command+R,
  `OptionShiftCmdR` = Option+Shift+Command+R, all `Code::KeyR`. Never a media key: those use an
  event tap, which needs Accessibility. A unit test proves every preset maps to `KeyR` with exactly
  those modifiers.
- Registering the new shortcut before dropping the old one keeps the old one when the new one is
  refused. `AlreadyRegistered` or `FailedToRegister` become
  `AppError::InvalidInput("⌃⌥R is already used by another app. Choose another shortcut.")` (with
  that preset's symbols).
- `GlobalHotKeyEvent::set_event_handler`: act only on `HotKeyState::Pressed` for the registered
  id, ignore presses within 500 ms of the last one, and call
  `recording_from_outside(app, OutsideRequest::Toggle)`.

## Detection (`detect/`)

- `state.rs`: a pure state machine. Time is passed in (`std::time::Instant` or milliseconds), so
  tests need no clock and no Core Audio. Inputs: microphone running or idle, our recording started,
  our recording stopped, tick, dismiss(id), snooze(id), enabled on or off. Outputs: effects (open a
  prompt, clear a prompt with a `DetectionClearReason`) and the next deadline to tick at. Rules:
  - A stretch is continuous microphone use; a break shorter than `DETECTION_GAP_MS` does not end
    it. A prompt opens after `DETECTION_SUSTAIN_MS` of one stretch.
  - Nothing while we record (`recording_started` clears an open prompt with `Recording`), and
    nothing for `DETECTION_COOLDOWN_MS` after we stop. A stretch still going when the cooldown ends
    counts as dismissed: it is the meeting just recorded.
  - Dismiss: no prompt again in this stretch, and none for the same calendar event in a later
    stretch. Snooze: no prompt until `DETECTION_SNOOZE_MS` has passed, whatever happens.
  - The microphone going idle (past the gap) clears an open prompt with `MicIdle`. Turning detection
    off clears it with `Disabled` and removes the listeners.
  - `dismiss` and `snooze` with an id that is not the open prompt return `AppError::NotFound`.
  - A new prompt gets a new id (`uuid::Uuid::new_v4()`).
- `mic.rs`: Core Audio with `objc2-core-audio` (already a dependency, with `block2` and
  `dispatch2`). Read `kAudioHardwarePropertyDefaultInputDevice` on the system object and
  `kAudioDevicePropertyDeviceIsRunningSomewhere` on that device. Listen with
  `AudioObjectAddPropertyListenerBlock` on a private serial dispatch queue, for both the default
  device (to move the second listener when it changes, for example when AirPods connect) and the
  running flag. The block owns what it needs (an `Arc`, a channel sender) and only sends; it never
  blocks and never touches a raw pointer. Remove each listener with
  `AudioObjectRemovePropertyListenerBlock` and the same block and queue; ignore errors from a
  device that is already gone. No input device: report idle and keep listening for one.
  Never start capture, never ask for microphone permission, never touch `AVCaptureDevice`.
- The app's name, best effort and optional: Core Audio's `kAudioHardwarePropertyProcessObjectList`,
  `kAudioProcessPropertyIsRunningInput`, `kAudioProcessPropertyPID` and
  `kAudioProcessPropertyBundleID`. Skip this app's pid and processes without a bundle id (system
  daemons report input with none). Name it with
  `objc2_app_kit::NSRunningApplication::runningApplicationWithProcessIdentifier(pid)` and
  `localizedName()`. If anything fails, `app_name` is `None`. Never guess a name.
- `correlate.rs`: a pure function choosing the event for a detection from
  `agenda.events_snapshot()`: an event that started, or starts within `DETECTION_EVENT_LEAD_MS`,
  and has not ended; skip events of 8 hours or longer (all-day blocks); prefer the latest start.
- The driver: one thread or task that receives microphone events, ticks at the state machine's
  deadline, applies effects (emit `meeting-detected` with a `MeetingDetection`, emit
  `meeting-detection-cleared` with a `DetectionCleared`), and calls `crate::tray::refresh`. It
  stops on `shutdown` and when detection is turned off. No polling loop: it sleeps until the next
  event or deadline.
- Never show, focus or activate the window, never bounce the Dock, never post a notification.

## Tests (required)

- State machine: sustain threshold, gaps shorter and longer than `DETECTION_GAP_MS`, nothing while
  recording, cooldown, a stretch spanning our stop counts as dismissed, dismiss per stretch and per
  event, snooze and its expiry, idle clears, disabled clears, wrong id is `NotFound`.
- Event choice: in progress, starting within the lead, too far ahead, ended, all-day skipped,
  latest start wins.
- Hotkey presets map to `KeyR` with exactly the right modifiers; no media key reachable.
- Elapsed title formatting; menu model (labels, enabled flags, the next-event rule, detection
  lines, Start vs Stop).
- Nothing in tests touches Core Audio listeners, the real menu bar or a real shortcut.

## Checks

In your worktree: `source scripts/env.sh`, `export CARGO_BUILD_JOBS=2`, then in `src-tauri`:
`cargo fmt --check`, `cargo clippy --all-targets` (no warnings), `cargo test`. Then report as
`docs/swarm/COMMON.md` says, including what you could not verify on real hardware (the menu bar,
the shortcut, a real meeting app using the microphone).
