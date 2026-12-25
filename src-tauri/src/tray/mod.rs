//! The menu bar item. Owned by `tray-detection`.
//!
//! A template image that follows the menu bar's light or dark look, a second image and the
//! elapsed time while recording, and a menu: Start or Stop Recording, the privacy mode, the next
//! calendar event (one click starts it when it begins within [`TRAY_START_LEAD_MS`]), the open
//! detection prompt with Snooze and Dismiss, Show or Hide Window, and Quit. Start and stop go
//! through `commands::recording_from_outside`, the path the window's buttons use too.
//!
//! The optional global shortcut lives here as well: `global-hotkey` on Carbon
//! `RegisterEventHotKey`, which needs no Accessibility permission. Only the [`HotkeyPreset`]
//! letter keys are ever registered; a media key would need an event tap, and that permission.
//! The shortcut manager is created and changed on the main thread only.
//!
//! Threads: `refresh` reads state in an async task and posts the finished menu to the main
//! thread without waiting for it. Nothing here ever waits for the main thread except
//! `set_hotkey`, which async commands call when Settings are saved. Quitting joins the detection thread
//! from the main thread, and that thread calls `refresh`, so any other wait would deadlock.
//!
//! [`TRAY_START_LEAD_MS`]: crate::contracts::TRAY_START_LEAD_MS

mod hotkey;
mod menu;

use std::sync::{
    Mutex, MutexGuard,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use objc2::MainThreadMarker;
use objc2_foundation::{NSDate, NSDateFormatter, NSDateFormatterStyle};
use tauri::{
    AppHandle, Manager, WindowEvent, Wry,
    async_runtime::JoinHandle,
    image::Image,
    menu::{IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
};

use crate::MAIN_WINDOW;
use crate::commands::{AppState, OutsideRequest, recording_from_outside};
use crate::contracts::{
    AppError, AppResult, CalendarEvent, HotkeyPreset, MeetingDetection, PermissionState,
    PrivacyMode, Settings, VoiceTypingHotkey, VoiceTypingState,
};
use menu::{Entry, MenuAction, MenuState};

const TRAY_ID: &str = "ai-notetaker";
const IDLE_ICON: Image<'static> = tauri::include_image!("./icons/tray/idle.png");
const RECORDING_ICON: Image<'static> = tauri::include_image!("./icons/tray/recording.png");
const HOTKEY_DEBOUNCE: Duration = Duration::from_millis(500);

/// Managed state: the item and the shortcut, once installed.
#[derive(Default)]
pub struct Tray {
    /// Main thread only: created, changed and dropped there.
    hotkeys: Mutex<Option<Hotkeys>>,
    /// The registered shortcut's id for the event handler, 0 for none.
    hotkey_id: AtomicU32,
    /// The registered Voice Typing shortcut's id for the event handler, 0 for none.
    voice_typing_hotkey_id: AtomicU32,
    last_press: Mutex<Option<Instant>>,
    installed: AtomicBool,
    shut_down: AtomicBool,
    /// Orders state reads, so an older refresh never overwrites a newer one.
    generation: AtomicU64,
    /// Main thread only.
    main: Mutex<MainThreadState>,
}

struct Hotkeys {
    manager: GlobalHotKeyManager,
    active: Option<(HotkeyPreset, HotKey)>,
    voice_typing: Option<(VoiceTypingHotkey, HotKey)>,
}

#[derive(Default)]
struct MainThreadState {
    menu_generation: u64,
    title_generation: u64,
    /// The image shown: `None` without an item.
    shown_recording: Option<bool>,
    /// The menu shown. Setting a menu closes the open one, so an unchanged menu is left alone.
    shown_menu: Vec<Entry>,
    /// The once-a-second title timer: only while recording, never more than one.
    timer: Option<JoinHandle<()>>,
}

impl MainThreadState {
    /// The item is gone, or new and still bare.
    fn forget_item(&mut self, shown_recording: Option<bool>) {
        self.shown_recording = shown_recording;
        self.shown_menu.clear();
    }
}

impl Tray {
    fn next_generation(&self) -> u64 {
        self.generation.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn main(&self) -> MutexGuard<'_, MainThreadState> {
        lock(&self.main)
    }

    fn is_live(&self) -> bool {
        self.installed.load(Ordering::Acquire) && !self.shut_down.load(Ordering::Acquire)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn menu_bar_error(error: impl std::fmt::Display) -> AppError {
    AppError::NotFound(format!("The menu bar item is not available: {error}"))
}

/// Creates the menu bar item when Settings has it on, and registers the shortcut when one is
/// chosen. Called once from `setup`, on the main thread.
pub fn install(app: &AppHandle) -> AppResult<()> {
    let tray = app
        .try_state::<Tray>()
        .ok_or_else(|| menu_bar_error("its state is missing"))?;
    let settings = app.state::<AppState>().store.settings()?;
    tray.installed.store(true, Ordering::Release);

    // Registered once: the menu handler outlives any one item.
    app.on_menu_event(on_menu_event);
    let handle = app.clone();
    GlobalHotKeyEvent::set_event_handler(Some(move |event| on_hotkey(&handle, event)));
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let handle = app.clone();
        // Keeps Show or Hide Window true to the window.
        window.on_window_event(move |event| {
            if matches!(
                event,
                WindowEvent::Focused(_) | WindowEvent::CloseRequested { .. }
            ) {
                refresh(&handle);
            }
        });
    }

    let item = if settings.tray_enabled {
        create_item(app, &tray)
    } else {
        Ok(())
    };
    let shortcut = match settings.global_hotkey {
        Some(preset) => set_hotkey_on_main(app, Some(preset)),
        None => Ok(()),
    };
    // Voice Typing registers its shortcut only when the user has explicitly enabled it; while
    // off (or without a chosen key) nothing is registered at all.
    let voice_shortcut = match crate::dictation::registered_hotkey(&settings) {
        Some(preset) => set_voice_typing_hotkey_on_main(app, Some(preset)),
        None => Ok(()),
    };
    refresh(app);
    item.and(shortcut).and(voice_shortcut)
}

/// Registers `preset` as the global shortcut in place of the current one, or removes it for
/// `None`. Runs on the main thread and waits for it there, except when it is called from the main
/// thread. Called before Settings are saved: `InvalidInput` when another app already holds the
/// shortcut, and the old one stays. Only key presses count, never releases or repeats.
pub fn set_hotkey(app: &AppHandle, preset: Option<HotkeyPreset>) -> AppResult<()> {
    // Waiting for the main thread from the main thread would never return.
    if MainThreadMarker::new().is_some() {
        return set_hotkey_on_main(app, preset);
    }
    let quitting = || AppError::Busy("The app is quitting.".into());
    let (reply, answer) = mpsc::sync_channel(1);
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = reply.send(set_hotkey_on_main(&handle, preset));
    })
    .map_err(|_| quitting())?;
    answer.recv().map_err(|_| quitting())?
}

fn set_hotkey_on_main(app: &AppHandle, preset: Option<HotkeyPreset>) -> AppResult<()> {
    let Some(tray) = app.try_state::<Tray>() else {
        return Err(AppError::InvalidInput(
            "Global shortcuts are not available.".into(),
        ));
    };
    if tray.shut_down.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut hotkeys = lock(&tray.hotkeys);
    let current = hotkeys
        .as_ref()
        .and_then(|hotkeys| hotkeys.active.map(|(preset, _)| preset));
    if current == preset {
        return Ok(());
    }

    let Some(preset) = preset else {
        if let Some(hotkeys) = hotkeys.as_mut()
            && let Some((_, old)) = hotkeys.active.take()
        {
            tray.hotkey_id.store(0, Ordering::Release);
            if let Err(error) = hotkeys.manager.unregister(old) {
                eprintln!("global shortcut: could not remove it: {error}");
            }
        }
        return Ok(());
    };

    if hotkeys.is_none() {
        let manager = GlobalHotKeyManager::new().map_err(|error| {
            AppError::InvalidInput(format!("Global shortcuts are not available: {error}"))
        })?;
        *hotkeys = Some(Hotkeys {
            manager,
            active: None,
            voice_typing: None,
        });
    }
    let Some(hotkeys) = hotkeys.as_mut() else {
        return Err(AppError::InvalidInput(
            "Global shortcuts are not available.".into(),
        ));
    };
    // The new one first: when it is refused, the old one keeps working.
    let new = hotkey::hotkey(preset);
    hotkeys
        .manager
        .register(new)
        .map_err(|error| hotkey::register_error(preset, &error))?;
    tray.hotkey_id.store(new.id(), Ordering::Release);
    if let Some((_, old)) = hotkeys.active.replace((preset, new))
        && let Err(error) = hotkeys.manager.unregister(old)
    {
        eprintln!("global shortcut: could not remove the previous one: {error}");
    }
    Ok(())
}

/// Registers `preset` as the Voice Typing shortcut in place of the current one, or removes it
/// for `None`. Runs on the main thread and waits for it there, except when called from the main
/// thread. Called before Settings are saved: `InvalidInput` when another app already holds the
/// shortcut, and the old one stays.
pub fn set_voice_typing_hotkey(
    app: &AppHandle,
    preset: Option<VoiceTypingHotkey>,
) -> AppResult<()> {
    // Waiting for the main thread from the main thread would never return.
    if MainThreadMarker::new().is_some() {
        return set_voice_typing_hotkey_on_main(app, preset);
    }
    let quitting = || AppError::Busy("The app is quitting.".into());
    let (reply, answer) = mpsc::sync_channel(1);
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = reply.send(set_voice_typing_hotkey_on_main(&handle, preset));
    })
    .map_err(|_| quitting())?;
    answer.recv().map_err(|_| quitting())?
}

fn set_voice_typing_hotkey_on_main(
    app: &AppHandle,
    preset: Option<VoiceTypingHotkey>,
) -> AppResult<()> {
    let Some(tray) = app.try_state::<Tray>() else {
        return Err(AppError::InvalidInput(
            "Global shortcuts are not available.".into(),
        ));
    };
    if tray.shut_down.load(Ordering::Acquire) {
        return Ok(());
    }
    let mut hotkeys = lock(&tray.hotkeys);
    let current = hotkeys
        .as_ref()
        .and_then(|hotkeys| hotkeys.voice_typing.map(|(preset, _)| preset));
    if current == preset {
        return Ok(());
    }

    let Some(preset) = preset else {
        if let Some(hotkeys) = hotkeys.as_mut()
            && let Some((_, old)) = hotkeys.voice_typing.take()
        {
            tray.voice_typing_hotkey_id.store(0, Ordering::Release);
            if let Err(error) = hotkeys.manager.unregister(old) {
                eprintln!("voice typing shortcut: could not remove it: {error}");
            }
        }
        return Ok(());
    };

    if hotkeys.is_none() {
        let manager = GlobalHotKeyManager::new().map_err(|error| {
            AppError::InvalidInput(format!("Global shortcuts are not available: {error}"))
        })?;
        *hotkeys = Some(Hotkeys {
            manager,
            active: None,
            voice_typing: None,
        });
    }
    let Some(hotkeys) = hotkeys.as_mut() else {
        return Err(AppError::InvalidInput(
            "Global shortcuts are not available.".into(),
        ));
    };
    // The new one first: when it is refused, the old one keeps working.
    let new = hotkey::voice_typing_hotkey(preset);
    hotkeys
        .manager
        .register(new)
        .map_err(|error| hotkey::voice_typing_register_error(preset, &error))?;
    tray.voice_typing_hotkey_id
        .store(new.id(), Ordering::Release);
    if let Some((_, old)) = hotkeys.voice_typing.replace((preset, new))
        && let Err(error) = hotkeys.manager.unregister(old)
    {
        eprintln!("voice typing shortcut: could not remove the previous one: {error}");
    }
    Ok(())
}

/// Shows or hides the item after Settings were saved, and refreshes it (the privacy mode may have
/// changed). The shortcut is `set_hotkey`'s. Any thread.
pub fn apply_settings(app: &AppHandle, settings: &Settings) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    if !tray.is_live() {
        return;
    }
    let enabled = settings.tray_enabled;
    let handle = app.clone();
    // Posted, never awaited: this runs on async workers.
    let posted = app.run_on_main_thread(move || {
        if let Err(error) = show_item(&handle, enabled) {
            eprintln!("menu bar: {error}");
        }
    });
    if let Err(error) = posted {
        eprintln!("menu bar: could not update the item: {error}");
    }
    refresh(app);
}

/// When the menu's calendar line changes by itself: the event comes within reach of one click, or
/// ends. Whoever watches the calendar refreshes then.
pub fn next_change(events: &[CalendarEvent], now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    menu::next_change(events, now)
}

/// Brings the title and menu up to date: recording and its time, privacy mode, next event,
/// detection prompt. Cheap, any thread, and a no-op before `install`.
pub fn refresh(app: &AppHandle) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    if !tray.is_live() {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Some(snapshot) = read_snapshot(&app).await else {
            return;
        };
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || apply_snapshot(&handle, snapshot));
    });
}

/// Removes the item and unregisters the shortcut. From `RunEvent::Exit`.
pub fn shutdown(app: &AppHandle) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    // From here on, a late refresh or timer tick does nothing.
    tray.shut_down.store(true, Ordering::Release);
    tray.hotkey_id.store(0, Ordering::Release);
    tray.voice_typing_hotkey_id.store(0, Ordering::Release);
    if MainThreadMarker::new().is_some() {
        shutdown_on_main(app);
    } else {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || shutdown_on_main(&handle));
    }
}

fn shutdown_on_main(app: &AppHandle) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    stop_timer(&tray);
    tray.main().forget_item(None);
    drop(app.remove_tray_by_id(TRAY_ID));
    // Dropping the manager unregisters the shortcut, here on the main thread.
    let hotkeys = lock(&tray.hotkeys).take();
    drop(hotkeys);
}

// ------------------------------------------------------------------ the item

/// Main thread.
fn show_item(app: &AppHandle, enabled: bool) -> AppResult<()> {
    let Some(tray) = app.try_state::<Tray>() else {
        return Ok(());
    };
    if tray.shut_down.load(Ordering::Acquire) {
        return Ok(());
    }
    let exists = app.tray_by_id(TRAY_ID).is_some();
    if enabled && !exists {
        create_item(app, &tray)?;
    } else if !enabled && exists {
        stop_timer(&tray);
        tray.main().forget_item(None);
        drop(app.remove_tray_by_id(TRAY_ID));
    }
    Ok(())
}

/// Main thread. The menu arrives with the next refresh.
fn create_item(app: &AppHandle, tray: &Tray) -> AppResult<()> {
    TrayIconBuilder::with_id(TRAY_ID)
        .icon_templated(IDLE_ICON)
        .tooltip("AI Notetaker")
        .show_menu_on_left_click(true)
        .build(app)
        .map_err(menu_bar_error)?;
    tray.main().forget_item(Some(false));
    Ok(())
}

/// What the menu needs, read off the main thread.
struct Snapshot {
    generation: u64,
    elapsed_ms: Option<i64>,
    detection: Option<MeetingDetection>,
    next_event: Option<CalendarEvent>,
    privacy: Option<PrivacyMode>,
    dictation: VoiceTypingState,
}

async fn read_snapshot(app: &AppHandle) -> Option<Snapshot> {
    let state = app.try_state::<AppState>()?;
    // Numbered before anything is read. Every change is followed by a refresh, so the refresh with
    // the highest number read everything after the last change.
    let generation = app.try_state::<Tray>()?.next_generation();
    let elapsed_ms = {
        let session = state.session.lock().await;
        session.as_ref().map(|session| session.state().elapsed_ms)
    };
    let privacy = state
        .store
        .settings()
        .ok()
        .map(|settings| settings.privacy_mode);
    let detection = crate::detect::current(app);
    let next_event = if crate::calendar::permission() == PermissionState::Granted {
        menu::next_event(&state.agenda.events_snapshot(), Utc::now())
    } else {
        None
    };
    let dictation = app
        .try_state::<crate::dictation::Dictation>()
        .map(|dictation| dictation.current_state())
        .unwrap_or(VoiceTypingState::Disabled);
    Some(Snapshot {
        generation,
        elapsed_ms,
        detection,
        next_event,
        privacy,
        dictation,
    })
}

/// The title beside the menu bar icon: elapsed time while recording, or a subtle hint while
/// Voice Typing is listening or transcribing without a meeting recording.
fn tray_title(
    recording: bool,
    elapsed_ms: Option<i64>,
    dictation: VoiceTypingState,
) -> Option<String> {
    if recording {
        elapsed_ms.map(menu::format_elapsed)
    } else {
        match dictation {
            VoiceTypingState::Listening => Some("Listening…".to_owned()),
            VoiceTypingState::Transcribing => Some("Transcribing…".to_owned()),
            VoiceTypingState::Disabled | VoiceTypingState::Idle => None,
        }
    }
}

/// Main thread.
fn apply_snapshot(app: &AppHandle, snapshot: Snapshot) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    if tray.shut_down.load(Ordering::Acquire) {
        return;
    }
    let Some(item) = app.tray_by_id(TRAY_ID) else {
        stop_timer(&tray);
        return;
    };
    let recording = snapshot.elapsed_ms.is_some();

    let (set_title, set_icon) = {
        let mut main = tray.main();
        if snapshot.generation <= main.menu_generation {
            // A newer refresh already ran.
            return;
        }
        main.menu_generation = snapshot.generation;
        let set_title = snapshot.generation > main.title_generation;
        if set_title {
            main.title_generation = snapshot.generation;
        }
        let set_icon = main.shown_recording != Some(recording);
        main.shown_recording = Some(recording);
        (set_title, set_icon)
    };

    let window_visible = app
        .get_webview_window(MAIN_WINDOW)
        .and_then(|window| window.is_visible().ok())
        .unwrap_or(false);
    let state = MenuState {
        recording,
        detection: snapshot.detection,
        next_event: snapshot.next_event,
        privacy: snapshot.privacy,
        window_visible,
    };
    let entries = menu::menu_model(&state, Utc::now(), &short_time());
    if tray.main().shown_menu != entries {
        match build_menu(app, &entries).and_then(|menu| item.set_menu(Some(menu))) {
            Ok(()) => tray.main().shown_menu = entries,
            Err(error) => eprintln!("menu bar: could not set the menu: {error}"),
        }
    }
    if set_icon {
        let icon = if recording { RECORDING_ICON } else { IDLE_ICON };
        if let Err(error) = item.set_icon_templated(Some(icon)) {
            eprintln!("menu bar: could not set the icon: {error}");
        }
    }
    if set_title {
        let _ = item.set_title(tray_title(
            recording,
            snapshot.elapsed_ms,
            snapshot.dictation,
        ));
    }

    if recording {
        start_timer(app, &tray);
    } else {
        stop_timer(&tray);
    }
}

/// The time of day as this Mac writes it, 12 or 24 hour as System Settings says. One formatter for
/// each refresh, so a changed setting shows at the next.
fn short_time() -> impl Fn(DateTime<Utc>) -> String {
    let formatter = NSDateFormatter::new();
    formatter.setDateStyle(NSDateFormatterStyle::NoStyle);
    formatter.setTimeStyle(NSDateFormatterStyle::ShortStyle);
    move |time| {
        let seconds = time.timestamp_millis() as f64 / 1_000.0;
        formatter
            .stringFromDate(&NSDate::dateWithTimeIntervalSince1970(seconds))
            .to_string()
    }
}

/// Main thread.
fn build_menu(app: &AppHandle, entries: &[Entry]) -> tauri::Result<Menu<Wry>> {
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            Entry::Item { id, label, enabled } => {
                // A single `&` marks a mnemonic and would vanish from "Q&A".
                let label = label.replace('&', "&&");
                items.push(Box::new(MenuItem::with_id(
                    app,
                    id.as_str(),
                    label,
                    *enabled,
                    None::<&str>,
                )?));
            }
            Entry::Separator => items.push(Box::new(PredefinedMenuItem::separator(app)?)),
        }
    }
    let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(|item| item.as_ref()).collect();
    Menu::with_items(app, &refs)
}

// ------------------------------------------------------------- title timer

/// Main thread. Starts the timer unless one is running.
fn start_timer(app: &AppHandle, tray: &Tray) {
    let mut main = tray.main();
    if main
        .timer
        .as_ref()
        .is_some_and(|timer| !timer.inner().is_finished())
    {
        return;
    }
    main.timer = Some(tauri::async_runtime::spawn(title_timer(app.clone())));
}

/// Main thread.
fn stop_timer(tray: &Tray) {
    let timer = tray.main().timer.take();
    if let Some(timer) = timer {
        timer.abort();
    }
}

async fn title_timer(app: AppHandle) {
    let mut ticks = tokio::time::interval(Duration::from_secs(1));
    ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    // The first tick is immediate; the refresh that started the timer set the title already.
    ticks.tick().await;
    loop {
        ticks.tick().await;
        let (Some(state), Some(tray)) = (app.try_state::<AppState>(), app.try_state::<Tray>())
        else {
            return;
        };
        if tray.shut_down.load(Ordering::Acquire) {
            return;
        }
        let reading = {
            let session = state.session.lock().await;
            session
                .as_ref()
                .map(|session| (tray.next_generation(), session.state().elapsed_ms))
        };
        let Some((generation, elapsed_ms)) = reading else {
            // Recording ended: the refresh puts the idle look back and stops this timer.
            refresh(&app);
            return;
        };
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || apply_title(&handle, generation, elapsed_ms));
    }
}

/// Main thread.
fn apply_title(app: &AppHandle, generation: u64, elapsed_ms: i64) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    if tray.shut_down.load(Ordering::Acquire) {
        return;
    }
    {
        let mut main = tray.main();
        if generation <= main.title_generation || main.shown_recording != Some(true) {
            return;
        }
        main.title_generation = generation;
    }
    if let Some(item) = app.tray_by_id(TRAY_ID) {
        let _ = item.set_title(Some(menu::format_elapsed(elapsed_ms)));
    }
}

// ------------------------------------------------------------------ clicks

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    let Some(action) = MenuAction::from_id(&event.id().0) else {
        return;
    };
    match action {
        MenuAction::StartDetected { event_id } => {
            recording_from_outside(app, OutsideRequest::Start { event_id });
        }
        MenuAction::Start => recording_from_outside(app, OutsideRequest::Start { event_id: None }),
        MenuAction::StartVoiceMemo => {
            recording_from_outside(app, OutsideRequest::StartVoiceMemo);
        }
        MenuAction::StartEvent { event_id } => recording_from_outside(
            app,
            OutsideRequest::Start {
                event_id: Some(event_id),
            },
        ),
        MenuAction::JoinEvent { event_id } => {
            recording_from_outside(app, OutsideRequest::JoinAndStart { event_id });
        }
        MenuAction::Stop => recording_from_outside(app, OutsideRequest::Stop),
        MenuAction::Snooze { detection_id } => {
            answer_prompt(app, detection_id, crate::detect::snooze);
        }
        MenuAction::Dismiss { detection_id } => {
            answer_prompt(app, detection_id, crate::detect::dismiss);
        }
        MenuAction::ShowWindow => {
            // The user asked for it: nothing else here shows or focuses the window.
            crate::show_main_window(app);
            refresh(app);
        }
        MenuAction::HideWindow => {
            if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
                let _ = window.hide();
            }
            refresh(app);
        }
        // The same path as Cmd+Q: the window saves, then the exit handler finalizes a
        // running recording.
        MenuAction::Quit => crate::quit::request(app),
    }
}

/// Dismiss and snooze wait for the detection thread's answer, so never on the main thread.
fn answer_prompt(app: &AppHandle, id: String, answer: fn(&AppHandle, &str) -> AppResult<()>) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(error) = answer(&app, &id) {
            eprintln!("menu bar: {error}");
        }
    });
}

fn on_hotkey(app: &AppHandle, event: GlobalHotKeyEvent) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    if tray.shut_down.load(Ordering::Acquire) {
        return;
    }
    // Voice Typing sees both edges so Hold mode can stop on release without any debounce.
    let voice_typing = tray.voice_typing_hotkey_id.load(Ordering::Acquire);
    if voice_typing != 0 && event.id() == voice_typing {
        let pressed = match event.state() {
            HotKeyState::Pressed => true,
            HotKeyState::Released => false,
        };
        crate::dictation::handle_hotkey(app, pressed);
        return;
    }
    if event.state() != HotKeyState::Pressed {
        return;
    }
    let registered = tray.hotkey_id.load(Ordering::Acquire);
    if registered == 0 || event.id() != registered {
        return;
    }
    if !accept_press(&mut lock(&tray.last_press), Instant::now()) {
        return;
    }
    recording_from_outside(app, OutsideRequest::Toggle);
}

/// A press within [`HOTKEY_DEBOUNCE`] of the last accepted one is ignored.
fn accept_press(last: &mut Option<Instant>, now: Instant) -> bool {
    if last.is_some_and(|at| now.saturating_duration_since(at) < HOTKEY_DEBOUNCE) {
        return false;
    }
    *last = Some(now);
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The wording depends on the Mac's settings; that it is a short time of day does not.
    #[test]
    fn the_macs_short_time_has_no_date_and_no_seconds() {
        let clock = short_time();
        let at = |text: &str| {
            clock(
                DateTime::parse_from_rfc3339(text)
                    .map(|time| time.with_timezone(&Utc))
                    .unwrap(),
            )
        };
        let time = at("2026-03-02T13:07:00Z");
        assert!(!time.is_empty() && time.chars().count() <= 12, "{time:?}");
        // Neither the day nor the seconds are in it.
        assert_eq!(time, at("2026-03-03T13:07:45Z"));
        assert_ne!(time, at("2026-03-02T13:08:00Z"));
    }

    #[test]
    fn presses_within_half_a_second_of_the_last_accepted_are_ignored() {
        let start = Instant::now();
        let mut last = None;
        assert!(accept_press(&mut last, start));
        assert!(!accept_press(&mut last, start + Duration::from_millis(1)));
        assert!(!accept_press(&mut last, start + Duration::from_millis(499)));
        assert!(accept_press(&mut last, start + Duration::from_millis(500)));
        assert!(!accept_press(&mut last, start + Duration::from_millis(900)));
        assert!(accept_press(
            &mut last,
            start + Duration::from_millis(1_000)
        ));
    }

    #[test]
    fn title_shows_elapsed_then_voice_typing_state() {
        assert_eq!(
            tray_title(true, Some(65_000), VoiceTypingState::Idle).as_deref(),
            Some("1:05")
        );
        assert_eq!(
            tray_title(false, None, VoiceTypingState::Listening).as_deref(),
            Some("Listening…")
        );
        assert_eq!(
            tray_title(false, None, VoiceTypingState::Transcribing).as_deref(),
            Some("Transcribing…")
        );
        assert_eq!(tray_title(false, None, VoiceTypingState::Idle), None);
        assert_eq!(tray_title(false, None, VoiceTypingState::Disabled), None);
        // A meeting recording keeps the elapsed title even if dictation state is stale.
        assert_eq!(
            tray_title(true, Some(5_000), VoiceTypingState::Listening).as_deref(),
            Some("0:05")
        );
    }
}
