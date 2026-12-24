//! The inbox's one thread. It sleeps until a message, an FSEvents report or the engine's next
//! deadline.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

use notify::{RecursiveMode, Watcher};

use super::engine::{Engine, Host};
use crate::contracts::{AppError, AppResult};

/// A copy reports many events. One look covers them all.
const BURST_QUIET: Duration = Duration::from_millis(200);
const BURST_MAX: Duration = Duration::from_secs(1);
/// Quitting waits this long and no longer: hashing and imports are picked up again next time.
const STOP_WAIT: Duration = Duration::from_millis(800);

pub(crate) enum Message {
    SettingsChanged,
    RecordingChanged,
    FolderChanged,
    /// Answered once the status says what came of it.
    ImportExisting(mpsc::Sender<()>),
    Finished(AppResult<()>),
    Stop,
}

pub(crate) struct Runner {
    sender: mpsc::Sender<Message>,
    stop: Arc<AtomicBool>,
    done: Mutex<mpsc::Receiver<()>>,
}

impl Runner {
    /// `stop` is the flag the engine reads, so that a hash in progress ends with it.
    pub(crate) fn spawn<H: Host + 'static>(
        engine: Engine<H>,
        sender: mpsc::Sender<Message>,
        messages: mpsc::Receiver<Message>,
        stop: Arc<AtomicBool>,
    ) -> AppResult<Self> {
        let (done_sender, done) = mpsc::channel();
        let (events, stopped) = (sender.clone(), Arc::clone(&stop));
        thread::Builder::new()
            .name("audio-inbox".into())
            .spawn(move || {
                run(engine, &messages, &events, &stopped);
                let _ = done_sender.send(());
            })
            .map_err(|error| AppError::Storage(format!("Could not start the inbox: {error}")))?;
        Ok(Self {
            sender,
            stop,
            done: Mutex::new(done),
        })
    }

    pub(crate) fn send(&self, message: Message) {
        let _ = self.sender.send(message);
    }

    pub(crate) fn shutdown(&self) {
        self.stop.store(true, Ordering::SeqCst);
        self.send(Message::Stop);
        let done = self
            .done
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = done.recv_timeout(STOP_WAIT);
    }
}

fn watch_folder(
    folder: &Path,
    events: mpsc::Sender<Message>,
) -> notify::Result<notify::RecommendedWatcher> {
    // Never block in this callback: stopping an FSEvents stream waits for it.
    let mut watcher = notify::recommended_watcher(move |_: notify::Result<notify::Event>| {
        let _ = events.send(Message::FolderChanged);
    })?;
    watcher.watch(folder, RecursiveMode::NonRecursive)?;
    Ok(watcher)
}

type Watched = ((PathBuf, (u64, u64)), notify::RecommendedWatcher);

fn run<H: Host>(
    mut engine: Engine<H>,
    messages: &mpsc::Receiver<Message>,
    events: &mpsc::Sender<Message>,
    stop: &AtomicBool,
) {
    let mut watched: Option<Watched> = None;
    let mut replies: Vec<mpsc::Sender<()>> = Vec::new();
    while !stop.load(Ordering::SeqCst) {
        let deadline = engine.step(Instant::now());

        let target = engine.watch_target();
        if watched.as_ref().map(|(folder, _)| folder) != target.as_ref() {
            watched = None;
            if let Some(target) = target {
                match watch_folder(&target.0, events.clone()) {
                    Ok(watcher) => {
                        watched = Some((target, watcher));
                        // Look again now that nothing can arrive unnoticed.
                        continue;
                    }
                    Err(_) => eprintln!("inbox: could not watch the folder; checking it instead"),
                }
            }
        }
        if deadline.is_none_or(|deadline| deadline > Instant::now()) {
            for reply in replies.drain(..) {
                let _ = reply.send(());
            }
        }

        let first = match deadline {
            Some(deadline) => {
                match messages.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(message) => Some(message),
                    Err(mpsc::RecvTimeoutError::Timeout) => None,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
            None => match messages.recv() {
                Ok(message) => Some(message),
                Err(_) => return,
            },
        };
        let Some(first) = first else {
            continue;
        };

        let mut handle = |message: Message| match message {
            Message::SettingsChanged => engine.settings_changed(),
            Message::RecordingChanged => engine.recording_changed(),
            // The next step looks at the folder.
            Message::FolderChanged => {}
            Message::ImportExisting(reply) => {
                engine.import_existing();
                replies.push(reply);
            }
            Message::Finished(result) => engine.import_finished(result, Instant::now()),
            Message::Stop => {}
        };
        let burst = matches!(first, Message::FolderChanged);
        handle(first);
        if burst {
            let until = Instant::now() + BURST_MAX;
            while Instant::now() < until && !stop.load(Ordering::SeqCst) {
                let Ok(message) = messages.recv_timeout(BURST_QUIET) else {
                    break;
                };
                handle(message);
            }
        }
        while let Ok(message) = messages.try_recv() {
            handle(message);
        }
    }
}
