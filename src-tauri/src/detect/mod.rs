//! Passive meeting detection. Owned by `tray-detection`.
//!
//! Signals that need no permission: Core Audio's `kAudioDevicePropertyDeviceIsRunningSomewhere`
//! on the default input device, followed across device changes, and the calendar events the app
//! already reads (`Agenda::events_snapshot`). Optionally the name of the app using the
//! microphone, from Core Audio's process objects: only processes with a bundle id, never this
//! app. The rules are in `docs/swarm/phase3.5/PLAN.md` ("Detection state machine") and the
//! `DETECTION_*` constants in `contracts.rs`.
//!
//! It never records by itself and never takes focus: it emits `meeting-detected` and
//! `meeting-detection-cleared`, and refreshes the menu bar item. Nothing else.

pub mod commands;
mod correlate;
mod mic;
#[cfg(test)]
mod qa_tests;
mod state;

use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, RecvTimeoutError, Sender, SyncSender},
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use chrono::{SecondsFormat, TimeDelta, Utc};
use tauri::{AppHandle, Emitter, Manager};

use crate::commands::AppState;
use crate::contracts::{
    AppError, AppResult, CalendarEvent, DetectionCleared, MeetingDetection, Settings, event,
};
use mic::{MicMonitor, MicSignal};
use state::{DetectionState, Effect};

/// Managed state: the listener and the state machine.
#[derive(Default)]
pub struct Detector {
    inner: Mutex<Option<DriverHandle>>,
    current: Arc<Mutex<Option<MeetingDetection>>>,
    our_recording: AtomicBool,
}

struct DriverHandle {
    tx: Sender<DriverEvent>,
    thread: Option<JoinHandle<()>>,
}

enum DriverEvent {
    Mic(MicSignal),
    RecordingStarted,
    RecordingStopped,
    Prompt {
        action: PromptAction,
        id: String,
        reply: SyncSender<AppResult<()>>,
    },
    Stop {
        emit_disabled: bool,
    },
}

#[derive(Debug, Clone, Copy)]
enum PromptAction {
    Dismiss,
    Snooze,
}

/// Starts listening when Settings has detection on. Called once from `setup`.
pub fn start(app: &AppHandle) -> AppResult<()> {
    let enabled = app
        .state::<AppState>()
        .store
        .settings()?
        .meeting_detection_enabled;
    if !enabled {
        return Ok(());
    }
    start_driver(app)
}

/// Starts or stops listening after Settings were saved. Turning it off clears an open prompt.
pub fn apply_settings(app: &AppHandle, settings: &Settings) {
    if settings.meeting_detection_enabled {
        if let Err(error) = start_driver(app) {
            eprintln!("detection: could not start listening: {error}");
        }
    } else {
        stop_driver(app, true);
    }
}

/// This app started recording: clear any prompt and suppress new ones.
pub fn recording_started(app: &AppHandle) {
    let Some(detector) = app.try_state::<Detector>() else {
        return;
    };
    detector.our_recording.store(true, Ordering::Release);
    let guard = detector
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(driver) = guard.as_ref() {
        let _ = driver.tx.send(DriverEvent::RecordingStarted);
    }
}

/// This app stopped recording: cooldown, and the stretch of microphone use still going on
/// counts as dismissed.
pub fn recording_stopped(app: &AppHandle) {
    let Some(detector) = app.try_state::<Detector>() else {
        return;
    };
    detector.our_recording.store(false, Ordering::Release);
    let guard = detector
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(driver) = guard.as_ref() {
        let _ = driver.tx.send(DriverEvent::RecordingStopped);
    }
}

/// The open prompt, if any.
pub fn current(app: &AppHandle) -> Option<MeetingDetection> {
    let detector = app.try_state::<Detector>()?;
    detector
        .current
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .clone()
}

/// `NotFound` when `id` is not the open prompt.
pub fn dismiss(app: &AppHandle, id: &str) -> AppResult<()> {
    prompt_action(app, PromptAction::Dismiss, id)
}

/// `NotFound` when `id` is not the open prompt.
pub fn snooze(app: &AppHandle, id: &str) -> AppResult<()> {
    prompt_action(app, PromptAction::Snooze, id)
}

/// Hands a dismiss or snooze to the driver and waits for its answer. The driver never waits
/// for anyone, so this returns promptly.
fn prompt_action(app: &AppHandle, action: PromptAction, id: &str) -> AppResult<()> {
    let not_open = || AppError::NotFound("That meeting prompt is no longer open.".into());
    let tx = app.try_state::<Detector>().and_then(|detector| {
        detector
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|driver| driver.tx.clone())
    });
    let tx = tx.ok_or_else(not_open)?;
    let (reply, answer) = mpsc::sync_channel(1);
    tx.send(DriverEvent::Prompt {
        action,
        id: id.to_owned(),
        reply,
    })
    .map_err(|_| not_open())?;
    answer.recv().map_err(|_| not_open())?
}

/// Removes the Core Audio listeners. From `RunEvent::Exit`.
pub fn shutdown(app: &AppHandle) {
    stop_driver(app, false);
}

fn start_driver(app: &AppHandle) -> AppResult<()> {
    let Some(detector) = app.try_state::<Detector>() else {
        return Ok(());
    };
    let mut guard = detector
        .inner
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if guard.is_some() {
        return Ok(());
    }

    let (tx, rx) = mpsc::channel::<DriverEvent>();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<AppResult<()>>(1);
    let app_handle = app.clone();
    let current = Arc::clone(&detector.current);
    let our_recording = detector.our_recording.load(Ordering::Acquire);
    let driver_tx = tx.clone();

    let thread = thread::Builder::new()
        .name("meeting-detector".into())
        .spawn(move || {
            run_driver(app_handle, current, our_recording, driver_tx, rx, ready_tx);
        })
        .map_err(|error| AppError::Audio(format!("Could not start detection thread: {error}")))?;

    match ready_rx.recv() {
        Ok(Ok(())) => {
            *guard = Some(DriverHandle {
                tx,
                thread: Some(thread),
            });
            Ok(())
        }
        Ok(Err(error)) => {
            let _ = thread.join();
            Err(error)
        }
        Err(_) => {
            let _ = thread.join();
            Err(AppError::Audio(
                "Detection thread stopped before listening.".into(),
            ))
        }
    }
}

fn stop_driver(app: &AppHandle, emit_disabled: bool) {
    let Some(detector) = app.try_state::<Detector>() else {
        return;
    };
    let handle = {
        let mut guard = detector
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        guard.take()
    };
    if let Some(mut handle) = handle {
        let _ = handle.tx.send(DriverEvent::Stop { emit_disabled });
        if let Some(thread) = handle.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_driver(
    app: AppHandle,
    current: Arc<Mutex<Option<MeetingDetection>>>,
    our_recording: bool,
    driver_tx: Sender<DriverEvent>,
    rx: mpsc::Receiver<DriverEvent>,
    ready_tx: SyncSender<AppResult<()>>,
) {
    // Core Audio's blocks send straight into this driver's own channel.
    let sink: mic::SignalSink = Arc::new(move |signal| {
        let _ = driver_tx.send(DriverEvent::Mic(signal));
    });
    let (mut monitor, initial_running) = match MicMonitor::start(sink) {
        Ok(started) => started,
        Err(error) => {
            let _ = ready_tx.send(Err(error));
            return;
        }
    };
    let _ = ready_tx.send(Ok(()));

    let origin = Instant::now();
    let now_ms = || u64::try_from(origin.elapsed().as_millis()).unwrap_or(u64::MAX);
    let mut sm = DetectionState::new(true, our_recording);

    // Seed initial state in case a call was already running when detection started.
    let t0 = now_ms();
    let matched = matched_event(&app);
    let effects = sm.mic_running(t0, initial_running, matched.as_ref().map(|e| e.id.as_str()));
    apply_effects(&app, &current, t0, effects, matched);

    loop {
        let received = match sm.next_deadline() {
            Some(deadline_ms) => {
                let wait_ms = deadline_ms.saturating_sub(now_ms());
                rx.recv_timeout(Duration::from_millis(wait_ms))
            }
            None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
        };

        match received {
            Ok(DriverEvent::Mic(signal)) => {
                let running = match signal {
                    MicSignal::DefaultDeviceChanged => monitor.rebind_default_input_device(),
                    MicSignal::RunningChanged => monitor.is_running(),
                };
                let t = now_ms();
                let matched = matched_event(&app);
                let effects = sm.mic_running(t, running, matched.as_ref().map(|e| e.id.as_str()));
                apply_effects(&app, &current, t, effects, matched);
            }
            Ok(DriverEvent::RecordingStarted) => {
                let t = now_ms();
                let effects = sm.recording_started(t);
                apply_effects(&app, &current, t, effects, None);
            }
            Ok(DriverEvent::RecordingStopped) => {
                let t = now_ms();
                let effects = sm.recording_stopped(t);
                apply_effects(&app, &current, t, effects, None);
            }
            Ok(DriverEvent::Prompt { action, id, reply }) => {
                let t = now_ms();
                let (effects, result) = match action {
                    PromptAction::Dismiss => sm.dismiss(t, &id),
                    PromptAction::Snooze => sm.snooze(t, &id),
                };
                // Also on `NotFound`: the clock may have just closed the prompt by itself.
                apply_effects(&app, &current, t, effects, None);
                let _ = reply.send(result);
            }
            Ok(DriverEvent::Stop { emit_disabled }) => {
                let t = now_ms();
                let effects = sm.set_enabled(t, false);
                if emit_disabled {
                    apply_effects(&app, &current, t, effects, None);
                } else {
                    *current
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                }
                break;
            }
            Err(RecvTimeoutError::Timeout) => {
                let t = now_ms();
                let matched = matched_event(&app);
                let effects = sm.tick(t, matched.as_ref().map(|e| e.id.as_str()));
                apply_effects(&app, &current, t, effects, matched);
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    // Removes both Core Audio listeners. Their blocks hold the last senders of `rx`.
    drop(monitor);
}

fn matched_event(app: &AppHandle) -> Option<CalendarEvent> {
    let state = app.try_state::<AppState>()?;
    let events = state.agenda.events_snapshot();
    correlate::pick_event(&events, Utc::now())
}

fn apply_effects(
    app: &AppHandle,
    current: &Arc<Mutex<Option<MeetingDetection>>>,
    now_ms: u64,
    effects: Vec<Effect>,
    matched_event: Option<CalendarEvent>,
) {
    if effects.is_empty() {
        return;
    }
    let mut matched_event = matched_event;
    for effect in effects {
        match effect {
            Effect::OpenPrompt { id, started_at_ms } => {
                let age_ms = now_ms.saturating_sub(started_at_ms) as i64;
                let started_at = (Utc::now() - TimeDelta::milliseconds(age_ms))
                    .to_rfc3339_opts(SecondsFormat::Secs, true);
                let detection = MeetingDetection {
                    id,
                    started_at,
                    app_name: mic::active_input_app_name(),
                    event: matched_event.take(),
                };
                *current
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(detection.clone());
                let _ = app.emit(event::MEETING_DETECTED, detection);
                crate::tray::refresh(app);
            }
            Effect::ClearPrompt { id, reason } => {
                *current
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                let _ = app.emit(
                    event::MEETING_DETECTION_CLEARED,
                    DetectionCleared { id, reason },
                );
                crate::tray::refresh(app);
            }
        }
    }
}
