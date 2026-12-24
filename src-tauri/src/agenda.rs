//! Keeps upcoming calendar events current and announces each brief on time.

use std::{
    sync::{Mutex, MutexGuard},
    time::Duration,
};

use chrono::{DateTime, SecondsFormat, TimeDelta, Utc};
use tauri::{AppHandle, Emitter, Manager, State, UserAttentionType};
use tokio::sync::Notify;

use crate::{
    calendar::{self, BriefSchedule, CalendarWatcher},
    commands::{AppState, blocking},
    contracts::{AppError, AppResult, CalendarEvent, MeetingBrief, PermissionState, event},
    tray,
};

const LOOKAHEAD: TimeDelta = TimeDelta::hours(24);
/// Safety net under change notifications.
const REFRESH_EVERY: Duration = Duration::from_secs(15 * 60);
/// Timers pause while the Mac sleeps, so check the clock more often close to a meeting.
const NEAR_CHECK: Duration = Duration::from_secs(60);
const NEAR: TimeDelta = TimeDelta::hours(1);

#[derive(Default)]
pub struct Agenda {
    schedule: Mutex<BriefSchedule>,
    watcher: Mutex<Option<CalendarWatcher>>,
    changed: Notify,
}

impl Agenda {
    fn schedule(&self) -> MutexGuard<'_, BriefSchedule> {
        self.schedule
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A known event by id.
    pub fn event(&self, id: &str) -> AppResult<CalendarEvent> {
        self.schedule()
            .events()
            .iter()
            .find(|event| event.id == id)
            .cloned()
            .ok_or_else(|| AppError::NotFound("That event is no longer in your calendar.".into()))
    }

    /// The events as last read: the next day, and the last quarter hour.
    pub fn events_snapshot(&self) -> Vec<CalendarEvent> {
        self.schedule().events().to_vec()
    }

    fn is_watching(&self) -> bool {
        self.watcher
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }

    fn watch(&self, app: &AppHandle) {
        let mut watcher = self
            .watcher
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if watcher.is_none() {
            let app = app.clone();
            // Without a watcher the periodic refresh still keeps the list current.
            *watcher = CalendarWatcher::start(Box::new(move || {
                app.state::<AppState>().agenda.changed.notify_one();
            }))
            .ok();
        }
    }
}

/// Until the next check: soon when a meeting is near, otherwise the refresh interval.
fn next_wait(next_due: Option<DateTime<Utc>>, now: DateTime<Utc>) -> Duration {
    match next_due {
        Some(due) if due - now <= NEAR => (due - now)
            .to_std()
            .unwrap_or(Duration::from_secs(1))
            .clamp(Duration::from_secs(1), NEAR_CHECK),
        _ => REFRESH_EVERY,
    }
}

/// Runs for the life of the app. Sleeps until something changes while there is no access.
pub fn run(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let mut refreshed: Option<tokio::time::Instant> = None;
        loop {
            if calendar::permission() != PermissionState::Granted {
                // Nothing read with calendar access outlives it.
                if let Err(error) = state.store.clear_calendar_cache() {
                    eprintln!("calendar: could not clear the cached events: {error}");
                }
                tray::refresh(&app);
                state.agenda.changed.notified().await;
                continue;
            }
            state.agenda.watch(&app);
            if refreshed.is_none_or(|at| at.elapsed() >= REFRESH_EVERY) {
                let now = Utc::now();
                let events = blocking(move || {
                    calendar::events_between(now - TimeDelta::minutes(15), now + LOOKAHEAD)
                });
                match events.await {
                    Ok(events) => {
                        // For the MCP server, which never asks EventKit itself.
                        let fetched_at = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
                        if let Err(error) = state.store.save_calendar_cache(&events, &fetched_at) {
                            eprintln!("calendar: could not cache events for MCP: {error}");
                        }
                        state.agenda.schedule().set_events(events);
                        let _ = app.emit(event::CALENDAR_CHANGED, ());
                    }
                    Err(AppError::CalendarDenied(_)) => {
                        if let Err(error) = state.store.clear_calendar_cache() {
                            eprintln!("calendar: could not clear the cached events: {error}");
                        }
                    }
                    Err(_) => {}
                }
                refreshed = Some(tokio::time::Instant::now());
            }

            let due = state.agenda.schedule().take_due(Utc::now());
            for event in due {
                if let Ok(brief) = calendar::build_brief(&state.store, &event) {
                    let _ = app.emit(event::BRIEF_READY, brief);
                    if let Some(window) = app.get_webview_window(crate::MAIN_WINDOW) {
                        // Bounces the Dock icon once when the app is in the background.
                        let _ =
                            window.request_user_attention(Some(UserAttentionType::Informational));
                    }
                }
            }

            // The menu's calendar line changes with the clock as well as with the calendar.
            tray::refresh(&app);

            let now = Utc::now();
            let next_due = {
                let schedule = state.agenda.schedule();
                [
                    schedule.next_due(now),
                    tray::next_change(schedule.events(), now),
                ]
                .into_iter()
                .flatten()
                .min()
            };
            tokio::select! {
                () = tokio::time::sleep(next_wait(next_due, now)) => {}
                () = state.agenda.changed.notified() => refreshed = None,
            }
        }
    });
}

#[tauri::command(async)]
pub fn get_calendar_permission(state: State<'_, AppState>) -> PermissionState {
    let permission = calendar::permission();
    // Access may have been turned on in System Settings, which sends no notification.
    if permission == PermissionState::Granted && !state.agenda.is_watching() {
        state.agenda.changed.notify_one();
    }
    permission
}

#[tauri::command]
pub async fn request_calendar_permission(state: State<'_, AppState>) -> AppResult<PermissionState> {
    let permission = calendar::request_permission().await?;
    state.agenda.changed.notify_one();
    Ok(permission)
}

/// The next 24 hours. `CalendarDenied` when the calendar cannot be read.
#[tauri::command(async)]
pub fn upcoming_events(state: State<'_, AppState>) -> AppResult<Vec<CalendarEvent>> {
    match calendar::permission() {
        PermissionState::Granted => Ok(state.agenda.schedule().events().to_vec()),
        _ => Err(AppError::CalendarDenied(
            "Allow calendar access to see upcoming meetings.".into(),
        )),
    }
}

/// Opens the event's call in the app or browser macOS uses for it. `NotFound` when the event has
/// no join link this app trusts.
#[tauri::command]
pub async fn join_meeting(app: AppHandle, event_id: String) -> AppResult<()> {
    join(&app, event_id).await
}

pub(crate) async fn join(app: &AppHandle, event_id: String) -> AppResult<()> {
    let event = app.state::<AppState>().agenda.event(&event_id)?;
    let url = event
        .join_url
        .ok_or_else(|| AppError::NotFound("This event has no link to join by.".into()))?;
    blocking(move || calendar::join::open(&url)).await
}

#[tauri::command(async)]
pub fn event_brief(state: State<'_, AppState>, event_id: String) -> AppResult<MeetingBrief> {
    let event = state.agenda.event(&event_id)?;
    calendar::build_brief(&state.store, &event)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_long_when_nothing_is_near_and_briefly_when_something_is() {
        let now = Utc::now();
        assert_eq!(next_wait(None, now), REFRESH_EVERY);
        assert_eq!(
            next_wait(Some(now + TimeDelta::hours(3)), now),
            REFRESH_EVERY
        );
        assert_eq!(
            next_wait(Some(now + TimeDelta::minutes(30)), now),
            NEAR_CHECK
        );
        assert_eq!(
            next_wait(Some(now + TimeDelta::seconds(20)), now),
            Duration::from_secs(20)
        );
        assert_eq!(
            next_wait(Some(now - TimeDelta::seconds(5)), now),
            Duration::from_secs(1)
        );
    }
}
