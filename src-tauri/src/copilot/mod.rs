//! The quiet live co-pilot: agenda tracking, decision and action markers, and prior-context
//! recall. Owned by `live-copilot`.
//!
//! Everything here is local keyword work over SQLite: no network and no language model, so
//! it behaves the same in Local-Only mode. Recall runs at most every
//! `COPILOT_RECALL_INTERVAL_SECS`, only after new final transcript arrived, and only while
//! `Settings::copilot_enabled` is on. It never takes focus: it only emits events.
//!
//! The public signatures below are the contract. `session.rs` calls `start`, `observe` and
//! `stop`; `commands.rs` calls `prepare_agenda`; `lib.rs` manages a `CopilotHub`.

mod agenda_seed;
pub mod commands;
mod engine;
mod terms;

#[cfg(test)]
mod tests;

use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Instant,
};

use tauri::{AppHandle, Emitter, Manager, async_runtime::JoinHandle};
use tokio::sync::mpsc;

use crate::{
    contracts::{
        AgendaOwner, AppResult, CalendarEvent, CopilotContext, PriorContextCard, TranscriptSegment,
        event,
    },
    storage::Store,
};

pub use agenda_seed::agenda_from_notes;

use engine::{CopilotEngine, run_recall_query};

/// Bounded channel for incoming final segments; a full channel drops work for the co-pilot
/// without ever blocking the recording or transcript pipeline.
const SEGMENT_CHANNEL_CAPACITY: usize = 64;

static NEXT_INSTANCE_ID: AtomicU64 = AtomicU64::new(1);

/// The co-pilot of the recording in progress, for the commands. Managed by Tauri.
#[derive(Default)]
pub struct CopilotHub {
    live: Mutex<Option<LiveCopilot>>,
}

impl CopilotHub {
    /// The running co-pilot, when a recording is in progress.
    pub fn current(&self) -> Option<LiveCopilot> {
        self.live
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    fn register(&self, copilot: LiveCopilot) {
        *self
            .live
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(copilot);
    }

    fn unregister_if_same(&self, instance_id: u64) {
        let mut guard = self
            .live
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard
            .as_ref()
            .is_some_and(|current| current.inner.instance_id == instance_id)
        {
            *guard = None;
        }
    }
}

struct LiveCopilotInner {
    instance_id: u64,
    meeting_id: Arc<str>,
    app: AppHandle,
    tx: mpsc::Sender<TranscriptSegment>,
    latest_cards: Arc<Mutex<Vec<PriorContextCard>>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

/// One recording's co-pilot. Cheap to clone; every clone is the same co-pilot.
#[derive(Clone)]
pub struct LiveCopilot {
    inner: Arc<LiveCopilotInner>,
}

impl LiveCopilot {
    pub fn meeting_id(&self) -> &str {
        &self.inner.meeting_id
    }

    /// Hands over a stored final segment. Ignores interim ones. Never blocks or fails the
    /// transcript: when the co-pilot falls behind, it drops work, not segments.
    pub fn observe(&self, segment: &TranscriptSegment) {
        if !segment.is_final {
            return;
        }
        let _ = self.inner.tx.try_send(segment.clone());
    }

    /// Latest prior-context cards for this recording.
    pub(crate) fn latest_context(&self) -> CopilotContext {
        let cards = self
            .inner
            .latest_cards
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        CopilotContext {
            meeting_id: self.inner.meeting_id.to_string(),
            cards,
        }
    }

    /// Ends recall and unregisters from the hub. Safe to call more than once.
    pub fn stop(&self) {
        if let Some(handle) = self
            .inner
            .task
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        {
            handle.abort();
        }
        if let Some(hub) = self.inner.app.try_state::<CopilotHub>() {
            hub.unregister_if_same(self.inner.instance_id);
        }
    }
}

/// When a recording starts: moves the calendar event's agenda to the meeting, or, when the
/// event has none, seeds it from the event's notes. Without an event, changes nothing.
pub fn prepare_agenda(
    store: &Store,
    meeting_id: &str,
    event: Option<&CalendarEvent>,
) -> AppResult<()> {
    let Some(event) = event else {
        return Ok(());
    };
    let claimed = store.claim_event_agenda(&event.id, meeting_id)?;
    if claimed.is_empty()
        && let Some(notes) = event.notes.as_deref()
    {
        let seeded = agenda_from_notes(notes);
        if !seeded.is_empty() {
            let owner = AgendaOwner::Meeting {
                meeting_id: meeting_id.to_owned(),
            };
            store.seed_agenda(&owner, &seeded)?;
        }
    }
    Ok(())
}

/// Starts the co-pilot of a recording and registers it with the `CopilotHub`.
pub fn start(app: &AppHandle, store: Arc<Store>, meeting_id: &str) -> AppResult<LiveCopilot> {
    let instance_id = NEXT_INSTANCE_ID.fetch_add(1, Ordering::Relaxed);
    let meeting_id_arc: Arc<str> = Arc::from(meeting_id);
    let (tx, rx) = mpsc::channel(SEGMENT_CHANNEL_CAPACITY);
    let latest_cards = Arc::new(Mutex::new(Vec::new()));

    let task = tauri::async_runtime::spawn(run_loop(
        app.clone(),
        store,
        meeting_id.to_owned(),
        rx,
        Arc::clone(&latest_cards),
    ));

    let live = LiveCopilot {
        inner: Arc::new(LiveCopilotInner {
            instance_id,
            meeting_id: meeting_id_arc,
            app: app.clone(),
            tx,
            latest_cards,
            task: Mutex::new(Some(task)),
        }),
    };

    if let Some(hub) = app.try_state::<CopilotHub>() {
        hub.register(live.clone());
    }
    Ok(live)
}

async fn run_loop(
    app: AppHandle,
    store: Arc<Store>,
    meeting_id: String,
    mut rx: mpsc::Receiver<TranscriptSegment>,
    latest_cards: Arc<Mutex<Vec<PriorContextCard>>>,
) {
    let mut engine = CopilotEngine::new(meeting_id);

    loop {
        let now = Instant::now();
        let next_delay = engine.next_recall_delay(now);

        match next_delay {
            Some(delay) => {
                tokio::select! {
                    maybe_seg = rx.recv() => {
                        let Some(segment) = maybe_seg else {
                            break;
                        };
                        handle_segment(&app, &store, &mut engine, &segment, &latest_cards).await;
                    }
                    () = tokio::time::sleep(delay) => {
                        run_recall_if_due(&app, &store, &mut engine, &latest_cards).await;
                    }
                }
            }
            None => {
                let Some(segment) = rx.recv().await else {
                    break;
                };
                handle_segment(&app, &store, &mut engine, &segment, &latest_cards).await;
            }
        }
    }
}

async fn handle_segment(
    app: &AppHandle,
    store: &Arc<Store>,
    engine: &mut CopilotEngine,
    segment: &TranscriptSegment,
    latest_cards: &Arc<Mutex<Vec<PriorContextCard>>>,
) {
    let now = Instant::now();
    let suggestions = engine.observe_segment(store, segment, now);
    for suggestion in suggestions {
        let _ = app.emit(event::AGENDA_SUGGESTION, suggestion);
    }
    run_recall_if_due(app, store, engine, latest_cards).await;
}

async fn run_recall_if_due(
    app: &AppHandle,
    store: &Arc<Store>,
    engine: &mut CopilotEngine,
    latest_cards: &Arc<Mutex<Vec<PriorContextCard>>>,
) {
    let now = Instant::now();
    let Some(plan) = engine.plan_recall(store, now) else {
        return;
    };
    let store_clone = Arc::clone(store);
    let result =
        tauri::async_runtime::spawn_blocking(move || run_recall_query(&store_clone, &plan)).await;
    if let Ok(Ok(cards)) = result
        && let Some(context) = engine.apply_recall_cards(cards)
    {
        *latest_cards
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = context.cards.clone();
        let _ = app.emit(event::COPILOT_CONTEXT, context);
    }
}
