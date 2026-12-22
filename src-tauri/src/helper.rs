//! Runs local models in a short-lived copy of this app.
//!
//! Measured on whisper.cpp: after a model is dropped in-process, 60 MB or more stays
//! resident and grows a little with every load. A process that exits gives all of it back.
//! It also contains crashes: ggml calls `abort()` on internal errors, which inside the app
//! would take a live recording down with it.
//!
//! The helper is this same executable started with [`HELPER_FLAG`], so nothing extra is
//! bundled. It exits when its input closes, so it cannot outlive the app.
//!
//! Wire format, little-endian. Request: `u32` length and JSON, then `u32` count and `f32`
//! samples. Response: `u8` status (0 is success), then `u32` length and body: whatever the
//! handler returned, or an error message.

use std::{
    io::{self, BufReader, Read, Write},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use serde::Serialize;

use crate::contracts::{AppError, AppResult};

pub const HELPER_FLAG: &str = "--model-helper";
/// How long an unused helper keeps its model loaded.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// A call that takes longer is treated as hung.
const CALL_TIMEOUT: Duration = Duration::from_secs(180);
/// 60 s at 16 kHz. Longer audio is sent in pieces, which keeps memory constant.
pub const MAX_SAMPLES: usize = 16_000 * 60;
const MAX_JSON_BYTES: usize = 1 << 20;
const MAX_RESPONSE_BYTES: usize = 4 << 20;
/// Marks where the protocol starts, in case anything printed to stdout during startup.
const READY: &[u8; 8] = b"NTHELP1\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelperKind {
    Whisper,
    Voice,
}

impl HelperKind {
    fn name(self) -> &'static str {
        match self {
            Self::Whisper => "whisper",
            Self::Voice => "voice",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        [Self::Whisper, Self::Voice]
            .into_iter()
            .find(|kind| kind.name() == name)
    }
}

/// Handles one request inside the helper process. Loads its model on first use and keeps
/// it for later calls.
pub type Handler = Box<dyn FnMut(&[u8], &[f32]) -> AppResult<Vec<u8>>>;

// ------------------------------------------------------------- app side

pub struct ModelHelper {
    command: Box<dyn Fn() -> AppResult<Command> + Send + Sync>,
    idle_timeout: Duration,
    call_timeout: Duration,
    running: Mutex<Option<Running>>,
}

struct Running {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    shared: Arc<Shared>,
}

/// What the watchdog needs without waiting for a call to finish.
struct Shared {
    child: Mutex<Child>,
    started: Instant,
    /// Milliseconds since `started` when the current call began or the last one ended.
    marked_ms: AtomicU64,
    busy: AtomicBool,
    dead: AtomicBool,
}

impl ModelHelper {
    pub fn new(kind: HelperKind) -> Self {
        Self::with_command(
            Box::new(move || {
                let exe = std::env::current_exe().map_err(|error| {
                    AppError::LocalModel(format!("Could not start the local model: {error}"))
                })?;
                let mut command = Command::new(exe);
                command.args([HELPER_FLAG, kind.name()]);
                Ok(command)
            }),
            IDLE_TIMEOUT,
            CALL_TIMEOUT,
        )
    }

    fn with_command(
        command: Box<dyn Fn() -> AppResult<Command> + Send + Sync>,
        idle_timeout: Duration,
        call_timeout: Duration,
    ) -> Self {
        Self {
            command,
            idle_timeout,
            call_timeout,
            running: Mutex::new(None),
        }
    }

    /// Sends one request and waits for the answer. Blocking, and calls are served one at a
    /// time: use `spawn_blocking` from async code. Starts the helper when needed.
    pub fn call(&self, request: &impl Serialize, samples: &[f32]) -> AppResult<Vec<u8>> {
        if samples.len() > MAX_SAMPLES {
            return Err(AppError::LocalModel(
                "Too much audio in one request.".into(),
            ));
        }
        let json =
            serde_json::to_vec(request).map_err(|error| AppError::LocalModel(error.to_string()))?;

        let mut slot = lock(&self.running);
        let reused = slot
            .as_ref()
            .is_some_and(|running| !running.shared.dead.load(Ordering::Acquire));
        if !reused {
            *slot = Some(self.start()?);
        }
        let began = Instant::now();
        let mut outcome = exchange(slot.as_mut(), &json, samples);
        if outcome.is_err() && reused && began.elapsed() < Duration::from_secs(1) {
            // The idle watchdog may have stopped it a moment ago. A fresh one gets one try.
            *slot = Some(self.start()?);
            outcome = exchange(slot.as_mut(), &json, samples);
        }
        match outcome {
            Ok(answer) => answer,
            Err(_) => {
                if let Some(running) = slot.take() {
                    running.shared.stop();
                }
                Err(AppError::LocalModel(
                    "The local model stopped unexpectedly. Try again, or choose a smaller model."
                        .into(),
                ))
            }
        }
    }

    /// Frees the model now instead of waiting for the idle timeout.
    pub fn stop(&self) {
        if let Some(running) = lock(&self.running).take() {
            running.shared.stop();
        }
    }

    fn start(&self) -> AppResult<Running> {
        let failed =
            |error: io::Error| AppError::LocalModel(format!("Could not start the model: {error}"));
        let mut child = (self.command)()?
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(failed)?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            return Err(AppError::LocalModel("Could not reach the model.".into()));
        };
        let shared = Arc::new(Shared {
            child: Mutex::new(child),
            started: Instant::now(),
            marked_ms: AtomicU64::new(0),
            busy: AtomicBool::new(true),
            dead: AtomicBool::new(false),
        });
        watch(Arc::clone(&shared), self.idle_timeout, self.call_timeout);

        let mut stdout = BufReader::new(stdout);
        if let Err(error) = wait_until_ready(&mut stdout) {
            shared.stop();
            return Err(failed(error));
        }
        shared.mark(false);
        Ok(Running {
            stdin,
            stdout,
            shared,
        })
    }
}

impl Drop for ModelHelper {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shared {
    fn mark(&self, busy: bool) {
        let now = u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.marked_ms.store(now, Ordering::Release);
        self.busy.store(busy, Ordering::Release);
    }

    fn since_mark(&self) -> Duration {
        self.started.elapsed().saturating_sub(Duration::from_millis(
            self.marked_ms.load(Ordering::Acquire),
        ))
    }

    fn stop(&self) {
        self.dead.store(true, Ordering::Release);
        let mut child = lock(&self.child);
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Stops the helper once it has been idle, or stuck, for too long.
fn watch(shared: Arc<Shared>, idle_timeout: Duration, call_timeout: Duration) {
    let tick = (idle_timeout / 10).clamp(Duration::from_millis(10), Duration::from_secs(5));
    std::thread::spawn(move || {
        while !shared.dead.load(Ordering::Acquire) {
            let limit = if shared.busy.load(Ordering::Acquire) {
                call_timeout
            } else {
                idle_timeout
            };
            if shared.since_mark() >= limit {
                shared.stop();
                return;
            }
            std::thread::sleep(tick);
        }
    });
}

/// The outer error means the helper is gone; the inner one is the handler's own answer.
fn exchange(
    running: Option<&mut Running>,
    json: &[u8],
    samples: &[f32],
) -> io::Result<AppResult<Vec<u8>>> {
    let running = running.ok_or(io::ErrorKind::NotConnected)?;
    running.shared.mark(true);
    let result = (|| {
        write_block(&mut running.stdin, json)?;
        write_len(&mut running.stdin, samples.len())?;
        let mut bytes = Vec::with_capacity(samples.len() * 4);
        for sample in samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        running.stdin.write_all(&bytes)?;
        running.stdin.flush()?;

        let mut status = [0_u8];
        running.stdout.read_exact(&mut status)?;
        let body = read_block(&mut running.stdout, MAX_RESPONSE_BYTES)?;
        Ok(if status[0] == 0 {
            Ok(body)
        } else {
            Err(AppError::LocalModel(
                String::from_utf8_lossy(&body).into_owned(),
            ))
        })
    })();
    running.shared.mark(false);
    result
}

fn wait_until_ready(input: &mut impl Read) -> io::Result<()> {
    let mut window = [0_u8; READY.len()];
    let mut byte = [0_u8];
    loop {
        input.read_exact(&mut byte)?;
        window.rotate_left(1);
        window[READY.len() - 1] = byte[0];
        if &window == READY {
            return Ok(());
        }
    }
}

// ---------------------------------------------------------- helper side

/// Serves requests until the app closes the pipe.
pub(crate) fn serve(mut handler: Handler) -> io::Result<()> {
    let mut input = BufReader::new(io::stdin().lock());
    let mut output = io::stdout().lock();
    output.write_all(READY)?;
    output.flush()?;
    loop {
        let json = match read_block(&mut input, MAX_JSON_BYTES) {
            Ok(json) => json,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        };
        let count = read_len(&mut input, MAX_SAMPLES)?;
        let mut bytes = vec![0_u8; count * 4];
        input.read_exact(&mut bytes)?;
        let samples: Vec<f32> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|sample| f32::from_le_bytes(*sample))
            .collect();
        drop(bytes);

        let (status, body) = match handler(&json, &samples) {
            Ok(body) => (0, body),
            Err(error) => (1, error.to_string().into_bytes()),
        };
        output.write_all(&[status])?;
        write_block(&mut output, &body)?;
        output.flush()?;
    }
}

fn write_len(output: &mut impl Write, len: usize) -> io::Result<()> {
    let len = u32::try_from(len).map_err(|_| io::ErrorKind::InvalidInput)?;
    output.write_all(&len.to_le_bytes())
}

fn write_block(output: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    write_len(output, bytes.len())?;
    output.write_all(bytes)
}

fn read_len(input: &mut impl Read, max: usize) -> io::Result<usize> {
    let mut len = [0_u8; 4];
    input.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > max {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(len)
}

fn read_block(input: &mut impl Read, max: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0_u8; read_len(input, max)?];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHILD: &str = "NOTETAKER_HELPER_TEST_CHILD";

    /// Not a test of its own: the tests below start this binary again to run it, so they
    /// exercise a real second process.
    #[test]
    fn child_entry() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let mut calls = 0;
        let result = serve(Box::new(move |json, samples| {
            calls += 1;
            let request: String = serde_json::from_slice(json).unwrap_or_default();
            match request.as_str() {
                "fail" => Err(AppError::LocalModel("no model here".into())),
                "crash" => std::process::abort(),
                "hang" => loop {
                    std::thread::sleep(Duration::from_secs(1));
                },
                _ => {
                    let sum: f32 = samples.iter().sum();
                    Ok(format!("{calls}:{request}:{sum}:{}", std::process::id()).into_bytes())
                }
            }
        }));
        std::process::exit(i32::from(result.is_err()));
    }

    fn helper(idle_ms: u64, call_ms: u64) -> ModelHelper {
        ModelHelper::with_command(
            Box::new(|| {
                let mut command = Command::new(std::env::current_exe().unwrap());
                command
                    .args(["--exact", "helper::tests::child_entry", "--nocapture"])
                    .env(CHILD, "1");
                Ok(command)
            }),
            Duration::from_millis(idle_ms),
            Duration::from_millis(call_ms),
        )
    }

    fn ask(helper: &ModelHelper, request: &str) -> AppResult<Vec<String>> {
        let body = helper.call(&request, &[1.0, 2.5])?;
        Ok(String::from_utf8(body)
            .unwrap()
            .split(':')
            .map(str::to_owned)
            .collect())
    }

    #[test]
    fn keeps_one_process_between_calls_and_passes_audio_through() {
        let helper = helper(60_000, 10_000);
        let first = ask(&helper, "a").unwrap();
        let second = ask(&helper, "b").unwrap();
        assert_eq!(first[..3], ["1", "a", "3.5"]);
        assert_eq!(second[..3], ["2", "b", "3.5"]);
        assert_eq!(first[3], second[3], "same process");
    }

    #[test]
    fn a_handler_error_is_reported_and_the_process_survives() {
        let helper = helper(60_000, 10_000);
        let before = ask(&helper, "a").unwrap();
        let error = ask(&helper, "fail").unwrap_err();
        assert_eq!(error.to_string(), "no model here");
        assert_eq!(ask(&helper, "b").unwrap()[3], before[3]);
    }

    #[test]
    fn a_crash_is_an_error_and_the_next_call_starts_fresh() {
        let helper = helper(60_000, 10_000);
        assert!(matches!(
            ask(&helper, "crash"),
            Err(AppError::LocalModel(_))
        ));
        assert_eq!(ask(&helper, "a").unwrap()[0], "1");
    }

    #[test]
    fn exits_when_idle_and_restarts_on_demand() {
        let helper = helper(150, 10_000);
        let first = ask(&helper, "a").unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !lock(&helper.running)
            .as_ref()
            .unwrap()
            .shared
            .dead
            .load(Ordering::Acquire)
        {
            assert!(Instant::now() < deadline, "helper did not exit when idle");
            std::thread::sleep(Duration::from_millis(20));
        }
        let second = ask(&helper, "b").unwrap();
        assert_ne!(first[3], second[3], "a new process");
    }

    #[test]
    fn a_hung_call_is_stopped() {
        let helper = helper(1_000, 1_500);
        assert!(ask(&helper, "hang").is_err());
    }

    #[test]
    fn oversized_audio_is_refused() {
        let helper = helper(60_000, 10_000);
        let audio = vec![0.0; MAX_SAMPLES + 1];
        assert!(helper.call(&"a", &audio).is_err());
    }
}
