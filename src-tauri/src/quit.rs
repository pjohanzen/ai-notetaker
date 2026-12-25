//! Saves unsaved notes before the app quits, however it is asked to. Owned by
//! `hardening-quit-export-watcher`.
//!
//! Cmd+Q, the Dock and logging out end in AppKit's `terminate:`, which Tauri does not report until
//! the web view is gone. tao's application delegate has no `applicationShouldTerminate:`, so
//! [`install`] adds one to its class. The menu bar item's Quit and any `AppHandle::exit` are turned
//! into the same `terminate:` ([`request`], [`exit_requested`]), so there is one path. It answers
//! `NSTerminateLater`, asks the window to save, waits for `quit_flushed` at most
//! `QUIT_FLUSH_TIMEOUT_MS`, and then lets AppKit go on.
//!
//! While AppKit waits for that reply it runs the main loop in `NSModalPanelRunLoopMode`. tao's
//! queue, which carries events to the web view, is a source in the common modes and is served
//! there, but tao skips it while one of its own callbacks is running. So `terminate:` is never
//! called from inside one: [`request`] only schedules it on the run loop. The reply is scheduled the
//! same way, so it does not depend on tao's queue at all.

use std::{
    ffi::CStr,
    sync::{
        Condvar, Mutex, MutexGuard, OnceLock,
        atomic::{AtomicPtr, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use objc2::{
    MainThreadMarker, ffi, msg_send,
    rc::Retained,
    runtime::{AnyClass, AnyObject, Imp, Sel},
    sel,
};
use objc2_app_kit::{NSApplication, NSApplicationTerminateReply};
use tauri::{AppHandle, Emitter, ExitRequestApi, Manager, RESTART_EXIT_CODE, State};

use crate::{
    MAIN_WINDOW,
    contracts::{AppError, AppResult, QUIT_FLUSH_TIMEOUT_MS, QuitFlush, event},
};

/// Managed state. What it guards is in statics: `applicationShouldTerminate:` is a C function, which
/// has no other way to reach it.
#[derive(Default)]
pub struct QuitGate;

/// An exit asked for this soon after a flush needs no second one. AppKit acts on
/// `replyToApplicationShouldTerminate(true)` within milliseconds; a shorter window means a
/// logout another app cancels does not let a later quit slip through without saving again.
const JUST_FLUSHED: Duration = Duration::from_secs(1);

/// Set once `applicationShouldTerminate:` is in place.
static APP: OnceLock<AppHandle> = OnceLock::new();
/// The application delegate, retained for good, so the flush thread can schedule the reply on it.
static DELEGATE: AtomicPtr<AnyObject> = AtomicPtr::new(std::ptr::null_mut());
static MACHINE: Mutex<Machine> = Mutex::new(Machine::new());
/// Signalled when the window answers.
static ANSWERED: Condvar = Condvar::new();

fn machine() -> MutexGuard<'static, Machine> {
    MACHINE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ------------------------------------------------------------ the states

/// Every way to quit, as plain values: time comes in, and what to do comes out.
#[derive(Debug)]
struct Machine {
    /// `None` is idle.
    flush: Option<Flush>,
    last_token: u32,
    flushed_at: Option<Instant>,
    /// An exit was prevented, and `terminate:` has not asked about it yet.
    holding_exit: bool,
}

#[derive(Debug, Clone, Copy)]
struct Flush {
    token: u32,
    deadline: Instant,
    answered: bool,
}

/// The answer to `applicationShouldTerminate:`.
#[derive(Debug, PartialEq, Eq)]
enum Terminate {
    Now,
    /// With a token when this call starts the flush.
    Later(Option<u32>),
}

#[derive(Debug, PartialEq, Eq)]
enum Wait {
    For(Duration),
    /// Reply now. Returned once per flush; the machine is idle again.
    Reply {
        answered: bool,
    },
    /// Another flush, or none.
    Over,
}

#[derive(Debug, PartialEq, Eq)]
enum Exit {
    Pass,
    Prevent,
    /// Prevent it, and ask AppKit to terminate instead.
    Terminate,
}

impl Machine {
    const fn new() -> Self {
        Self {
            flush: None,
            last_token: 0,
            flushed_at: None,
            holding_exit: false,
        }
    }

    fn terminate(&mut self, now: Instant, has_window: bool) -> Terminate {
        self.holding_exit = false;
        if self.flush.is_some() {
            return Terminate::Later(None);
        }
        if !has_window {
            return Terminate::Now;
        }
        self.last_token = self.last_token.wrapping_add(1);
        self.flush = Some(Flush {
            token: self.last_token,
            deadline: now + Duration::from_millis(QUIT_FLUSH_TIMEOUT_MS),
            answered: false,
        });
        Terminate::Later(Some(self.last_token))
    }

    /// The window saved. `false` for an old or unknown token.
    fn answer(&mut self, token: u32) -> bool {
        match &mut self.flush {
            Some(flush) if flush.token == token => {
                flush.answered = true;
                true
            }
            _ => false,
        }
    }

    fn wait(&mut self, token: u32, now: Instant) -> Wait {
        match self.flush {
            Some(flush) if flush.token == token => {
                if !flush.answered && now < flush.deadline {
                    return Wait::For(flush.deadline - now);
                }
                // Idle right away: a logout another app cancels leaves us running, and the next
                // quit has to save again.
                self.flush = None;
                self.flushed_at = Some(now);
                Wait::Reply {
                    answered: flush.answered,
                }
            }
            _ => Wait::Over,
        }
    }

    /// Forgets a flush that could not be started.
    fn abandon(&mut self) {
        self.flush = None;
    }

    fn exit(&mut self, now: Instant, code: Option<i32>, installed: bool) -> Exit {
        // No code: the last window closed, which it only does after saving. A restart cannot be
        // prevented. Not installed: nothing would wait for the window.
        if !installed || code.is_none() || code == Some(RESTART_EXIT_CODE) {
            return Exit::Pass;
        }
        if self.flush.is_some() {
            // The pending `terminate:` ends the app, within the timeout.
            return Exit::Prevent;
        }
        let just_flushed = self
            .flushed_at
            .is_some_and(|at| now.saturating_duration_since(at) < JUST_FLUSHED);
        // Prevented once and `terminate:` never asked: AppKit is not going to end the app, so the
        // second time goes through.
        if just_flushed || self.holding_exit {
            return Exit::Pass;
        }
        self.holding_exit = true;
        Exit::Terminate
    }
}

// ------------------------------------------------------------ install

/// From `setup`, on the main thread.
pub fn install(app: &AppHandle) -> AppResult<()> {
    let failed = |why: &str| AppError::Storage(why.to_owned());
    let mtm =
        MainThreadMarker::new().ok_or_else(|| failed("It was not set up on the main thread."))?;
    if APP.get().is_some() {
        return Ok(());
    }
    let ns_app = NSApplication::sharedApplication(mtm);
    let delegate = ns_app
        .delegate()
        .ok_or_else(|| failed("The app has no delegate."))?;
    let object: &AnyObject = (*delegate).as_ref();
    add_methods(object.class())?;
    // AppKit notes what a delegate responds to when it is set, which was before this ran.
    ns_app.setDelegate(None);
    ns_app.setDelegate(Some(&delegate));
    // Kept for the life of the app; tao holds it that long anyway.
    let raw = Retained::into_raw(delegate);
    DELEGATE.store(raw.cast(), Ordering::Release);
    let _ = APP.set(app.clone());
    Ok(())
}

/// Adds `applicationShouldTerminate:`, and the method the reply is scheduled on, to `class`. Does
/// nothing when the class already decides about terminating: that is not ours to replace.
fn add_methods(class: &AnyClass) -> AppResult<()> {
    let taken =
        || AppError::Storage("Something else already decides when the app may quit.".to_owned());
    if class.responds_to(sel!(applicationShouldTerminate:)) {
        return Err(taken());
    }
    type Method = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
    type Question =
        extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> NSApplicationTerminateReply;
    let add = |name: Sel, imp: Imp, types: &CStr| {
        // SAFETY: `class` is a registered class, and `types` describes `imp` exactly.
        let added = unsafe {
            ffi::class_addMethod(
                std::ptr::from_ref(class).cast_mut(),
                name,
                imp,
                types.as_ptr(),
            )
        };
        added.as_bool()
    };
    // SAFETY: the runtime calls an `IMP` with the signature its type string gives, never as `Imp`.
    let reply = unsafe { std::mem::transmute::<Method, Imp>(reply_to_quit) };
    // SAFETY: as above.
    let question = unsafe { std::mem::transmute::<Question, Imp>(should_terminate) };
    add(sel!(aiNotetakerReplyToQuit:), reply, c"v@:@");
    // `Q` is `NSUInteger`, which `NSApplicationTerminateReply` is.
    if add(sel!(applicationShouldTerminate:), question, c"Q@:@") {
        Ok(())
    } else {
        Err(taken())
    }
}

// ------------------------------------------------------------ AppKit

/// `applicationShouldTerminate:`. Main thread, and it never panics.
extern "C-unwind" fn should_terminate(
    _delegate: *mut AnyObject,
    _cmd: Sel,
    _sender: *mut AnyObject,
) -> NSApplicationTerminateReply {
    let Some(app) = APP.get() else {
        return NSApplicationTerminateReply::TerminateNow;
    };
    // A window hidden by closing it still holds its unsaved text.
    let has_window = app.get_webview_window(MAIN_WINDOW).is_some();
    let token = match machine().terminate(Instant::now(), has_window) {
        Terminate::Now => return NSApplicationTerminateReply::TerminateNow,
        Terminate::Later(None) => return NSApplicationTerminateReply::TerminateLater,
        Terminate::Later(Some(token)) => token,
    };
    let handle = app.clone();
    let started = thread::Builder::new()
        .name("quit-flush".into())
        .spawn(move || flush(&handle, token));
    match started {
        Ok(_) => NSApplicationTerminateReply::TerminateLater,
        Err(error) => {
            eprintln!("quit: could not wait for the window to save: {error}");
            machine().abandon();
            NSApplicationTerminateReply::TerminateNow
        }
    }
}

/// Asks the window to save, waits, and schedules the reply. On its own thread.
fn flush(app: &AppHandle, token: u32) {
    if let Err(error) = app.emit(event::FLUSH_BEFORE_QUIT, QuitFlush { token }) {
        eprintln!("quit: could not ask the window to save: {error}");
        machine().answer(token);
    }
    let mut state = machine();
    loop {
        match state.wait(token, Instant::now()) {
            Wait::For(left) => {
                state = ANSWERED
                    .wait_timeout(state, left)
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .0;
            }
            Wait::Reply { answered } => {
                if !answered {
                    eprintln!("quit: the window did not answer in time; quitting without it");
                }
                break;
            }
            Wait::Over => return,
        }
    }
    drop(state);
    let delegate = DELEGATE.load(Ordering::Acquire);
    if delegate.is_null() {
        return;
    }
    // SAFETY: the delegate is retained for good, and this method may be called from any thread. It
    // queues the message on the main run loop in the common modes, the modal one among them.
    unsafe {
        let () = msg_send![
            delegate,
            performSelectorOnMainThread: sel!(aiNotetakerReplyToQuit:),
            withObject: std::ptr::null_mut::<AnyObject>(),
            waitUntilDone: false,
        ];
    }
}

/// Lets AppKit go on terminating. Scheduled once per flush, so it runs once.
extern "C-unwind" fn reply_to_quit(_delegate: *mut AnyObject, _cmd: Sel, _sender: *mut AnyObject) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    NSApplication::sharedApplication(mtm).replyToApplicationShouldTerminate(true);
}

/// Quits the way Cmd+Q does, after the window has saved. Any thread; returns at once.
pub(crate) fn request(app: &AppHandle) {
    let handle = app.clone();
    let posted = app.run_on_main_thread(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            handle.exit(0);
            return;
        };
        let ns_app = NSApplication::sharedApplication(mtm);
        // Scheduled, not called: this may run inside one of tao's callbacks.
        // SAFETY: `terminate:` takes one object argument, which may be nil.
        unsafe {
            let () = msg_send![
                &*ns_app,
                performSelectorOnMainThread: sel!(terminate:),
                withObject: std::ptr::null_mut::<AnyObject>(),
                waitUntilDone: false,
            ];
        }
    });
    if let Err(error) = posted {
        eprintln!("quit: could not ask AppKit to quit: {error}");
        app.exit(0);
    }
}

/// From `RunEvent::ExitRequested`. `code` is `None` when the last window closed by itself, which
/// it only does after saving.
pub fn exit_requested(app: &AppHandle, code: Option<i32>, api: &ExitRequestApi) {
    let decision = machine().exit(Instant::now(), code, APP.get().is_some());
    match decision {
        Exit::Pass => {}
        Exit::Prevent => api.prevent_exit(),
        Exit::Terminate => {
            api.prevent_exit();
            request(app);
        }
    }
}

/// The window has saved what it could. An old or unknown token does nothing.
#[tauri::command(async)]
pub fn quit_flushed(_gate: State<'_, QuitGate>, token: u32) -> AppResult<()> {
    if machine().answer(token) {
        ANSWERED.notify_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use objc2::{
        ClassType, define_class,
        rc::Retained,
        runtime::{NSObject, NSObjectProtocol},
    };

    use super::*;

    const TIMEOUT: Duration = Duration::from_millis(QUIT_FLUSH_TIMEOUT_MS);
    const MS: Duration = Duration::from_millis(1);

    fn started(machine: &mut Machine, now: Instant) -> u32 {
        match machine.terminate(now, true) {
            Terminate::Later(Some(token)) => token,
            other => panic!("expected a flush to start, got {other:?}"),
        }
    }

    #[test]
    fn an_answer_ends_the_flush_with_exactly_one_reply() {
        let (mut machine, start) = (Machine::new(), Instant::now());
        let token = started(&mut machine, start);
        assert_eq!(machine.wait(token, start), Wait::For(TIMEOUT));
        assert_eq!(machine.wait(token, start + MS), Wait::For(TIMEOUT - MS));
        assert!(machine.answer(token));
        assert_eq!(
            machine.wait(token, start + MS),
            Wait::Reply { answered: true }
        );
        // Nothing replies a second time, and a late answer means nothing.
        assert_eq!(machine.wait(token, start + TIMEOUT), Wait::Over);
        assert!(!machine.answer(token));
    }

    #[test]
    fn without_an_answer_the_flush_ends_at_the_deadline() {
        let (mut machine, start) = (Machine::new(), Instant::now());
        let token = started(&mut machine, start);
        assert_eq!(machine.wait(token, start + TIMEOUT - MS), Wait::For(MS));
        assert_eq!(
            machine.wait(token, start + TIMEOUT),
            Wait::Reply { answered: false }
        );
        assert_eq!(machine.wait(token, start + TIMEOUT), Wait::Over);
    }

    #[test]
    fn a_second_quit_while_saving_starts_nothing() {
        let (mut machine, start) = (Machine::new(), Instant::now());
        let token = started(&mut machine, start);
        assert_eq!(machine.terminate(start + MS, true), Terminate::Later(None));
        // Neither the deadline nor the token moved.
        assert_eq!(
            machine.wait(token, start + TIMEOUT),
            Wait::Reply { answered: false }
        );
    }

    #[test]
    fn wrong_and_old_tokens_do_nothing() {
        let (mut machine, start) = (Machine::new(), Instant::now());
        assert!(!machine.answer(0));
        assert!(!machine.answer(1));
        let first = started(&mut machine, start);
        assert!(!machine.answer(first + 1));
        assert_eq!(machine.wait(first, start), Wait::For(TIMEOUT));
        assert_eq!(
            machine.wait(first, start + TIMEOUT),
            Wait::Reply { answered: false }
        );

        // A logout another app cancelled: the next quit saves again, under a new token.
        let later = start + TIMEOUT + MS;
        let second = started(&mut machine, later);
        assert_ne!(first, second);
        assert!(!machine.answer(first));
        assert_eq!(machine.wait(first, later), Wait::Over);
        assert_eq!(machine.wait(second, later), Wait::For(TIMEOUT));
    }

    #[test]
    fn with_no_window_there_is_nothing_to_wait_for() {
        let (mut machine, now) = (Machine::new(), Instant::now());
        assert_eq!(machine.terminate(now, false), Terminate::Now);
        assert!(!machine.answer(1));
    }

    #[test]
    fn a_flush_that_cannot_start_leaves_the_machine_idle() {
        let (mut machine, now) = (Machine::new(), Instant::now());
        started(&mut machine, now);
        machine.abandon();
        started(&mut machine, now);
    }

    #[test]
    fn an_exit_with_a_code_is_turned_into_terminate_once() {
        let (mut machine, start) = (Machine::new(), Instant::now());
        assert_eq!(machine.exit(start, Some(0), true), Exit::Terminate);
        // `terminate:` never asked, so the same exit is not held a second time.
        assert_eq!(machine.exit(start + MS, Some(0), true), Exit::Pass);

        let mut machine = Machine::new();
        assert_eq!(machine.exit(start, Some(0), true), Exit::Terminate);
        let token = started(&mut machine, start);
        // While the window saves, nothing else may end the app.
        assert_eq!(machine.exit(start + MS, Some(0), true), Exit::Prevent);
        assert_eq!(machine.exit(start + MS, Some(0), true), Exit::Prevent);
        assert!(machine.answer(token));
        assert!(matches!(
            machine.wait(token, start + MS),
            Wait::Reply { .. }
        ));
        // Just flushed: no second flush. Later it is a new exit.
        assert_eq!(machine.exit(start + 2 * MS, Some(0), true), Exit::Pass);
        assert_eq!(
            machine.exit(start + MS + JUST_FLUSHED, Some(0), true),
            Exit::Terminate
        );
    }

    #[test]
    fn a_cancelled_logout_followed_by_later_exit_flushes_again() {
        let (mut machine, start) = (Machine::new(), Instant::now());
        let first = started(&mut machine, start);
        assert!(machine.answer(first));
        let replied = start + MS;
        assert_eq!(machine.wait(first, replied), Wait::Reply { answered: true });

        // AppKit's own exit right after the reply is let through without another flush.
        assert_eq!(machine.exit(replied, Some(0), true), Exit::Pass);
        // A logout another app cancels leaves the app running; inside the window an exit
        // still looks like that immediate one.
        assert_eq!(
            machine.exit(replied + JUST_FLUSHED - MS, Some(0), true),
            Exit::Pass
        );
        // Once the window has passed, the same exit must flush again under a fresh token.
        let later = replied + JUST_FLUSHED;
        assert_eq!(machine.exit(later, Some(0), true), Exit::Terminate);
        let second = started(&mut machine, later);
        assert_ne!(second, first);
        assert!(!machine.answer(first));
        assert_eq!(machine.wait(second, later), Wait::For(TIMEOUT));
        assert!(machine.answer(second));
        assert_eq!(
            machine.wait(second, later + MS),
            Wait::Reply { answered: true }
        );
    }

    #[test]
    fn a_closed_window_a_restart_and_a_missing_hook_pass() {
        let (mut machine, now) = (Machine::new(), Instant::now());
        assert_eq!(machine.exit(now, None, true), Exit::Pass);
        assert_eq!(machine.exit(now, Some(RESTART_EXIT_CODE), true), Exit::Pass);
        assert_eq!(machine.exit(now, Some(0), false), Exit::Pass);
        started(&mut machine, now);
        assert_eq!(machine.exit(now, None, true), Exit::Pass);
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "AiNotetakerQuitTestDelegate"]
        struct TestDelegate;

        unsafe impl NSObjectProtocol for TestDelegate {}
    );

    /// The method really is added and can be called with the types it declares. This sends the
    /// message to a class of its own; only a real Mac session shows that AppKit sends it.
    #[test]
    fn the_method_is_added_to_a_class_once() {
        let class = TestDelegate::class();
        assert!(!class.responds_to(sel!(applicationShouldTerminate:)));
        add_methods(class).unwrap();
        assert!(class.responds_to(sel!(applicationShouldTerminate:)));
        assert!(class.responds_to(sel!(aiNotetakerReplyToQuit:)));
        assert!(add_methods(class).is_err());

        // SAFETY: a plain `NSObject` subclass with no state.
        let delegate: Retained<TestDelegate> = unsafe { msg_send![class, new] };
        // Nothing is installed in a test, so it says to quit now.
        // SAFETY: the signature registered above; debug builds check it against the class.
        let reply: NSApplicationTerminateReply = unsafe {
            msg_send![
                &*delegate,
                applicationShouldTerminate: std::ptr::null_mut::<AnyObject>()
            ]
        };
        assert_eq!(reply, NSApplicationTerminateReply::TerminateNow);
    }
}
