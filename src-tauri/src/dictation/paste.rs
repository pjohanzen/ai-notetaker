//! Safe `NSPasteboard` save/restore and synthetic Cmd+V delivery for Voice Typing.
//!
//! All pasteboard helpers operate on `&NSPasteboard` so tests use a private pasteboard and never
//! touch the user's real clipboard.

use std::{ffi::c_void, ptr, time::Duration};

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeString};
use objc2_foundation::NSString;
use tauri::AppHandle;

use crate::contracts::{AppError, AppResult};

const PASTEBOARD_ERROR: &str = "macOS did not accept the copy. Try again.";
const KEYCODE_V: u16 = 9;
const CG_EVENT_FLAG_MASK_COMMAND: u64 = 0x0010_0000;
const CG_HID_EVENT_TAP: u32 = 0;
const PASTE_RESTORE_DELAY: Duration = Duration::from_millis(200);

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreateKeyboardEvent(
        source: *const c_void,
        virtual_key: u16,
        key_down: bool,
    ) -> *mut c_void;
    fn CGEventSetFlags(event: *mut c_void, flags: u64);
    fn CGEventPost(tap: u32, event: *mut c_void);
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: *const c_void);
}

/// What the general pasteboard held before a dictated paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PasteboardSnapshot {
    pub string: Option<String>,
    pub html: Option<String>,
}

/// Captures the plain string and HTML representations of `pasteboard`.
pub fn snapshot_pasteboard(pasteboard: &NSPasteboard) -> PasteboardSnapshot {
    // SAFETY: both are constant AppKit string globals.
    let (html_type, string_type) = unsafe { (NSPasteboardTypeHTML, NSPasteboardTypeString) };
    PasteboardSnapshot {
        string: pasteboard
            .stringForType(string_type)
            .map(|text| text.to_string()),
        html: pasteboard
            .stringForType(html_type)
            .map(|html| html.to_string()),
    }
}

/// Clears `pasteboard`, writes `text` as a plain string, and returns the resulting change count.
pub fn write_dictated_text(pasteboard: &NSPasteboard, text: &str) -> AppResult<isize> {
    pasteboard.clearContents();
    let text_ns = NSString::from_str(text);
    // SAFETY: `NSPasteboardTypeString` is a constant AppKit string global.
    let wrote = pasteboard.setString_forType(&text_ns, unsafe { NSPasteboardTypeString });
    if !wrote {
        return Err(AppError::Storage(PASTEBOARD_ERROR.into()));
    }
    Ok(pasteboard.changeCount())
}

/// Restores `snapshot` only when nobody else wrote to `pasteboard` since `expected_change_count`.
/// Returns `false` without touching the pasteboard when the change count moved on.
pub fn restore_pasteboard_if_unchanged(
    pasteboard: &NSPasteboard,
    expected_change_count: isize,
    snapshot: &PasteboardSnapshot,
) -> bool {
    if pasteboard.changeCount() != expected_change_count {
        return false;
    }
    pasteboard.clearContents();
    // SAFETY: both are constant AppKit string globals.
    let (html_type, string_type) = unsafe { (NSPasteboardTypeHTML, NSPasteboardTypeString) };
    if let Some(html) = &snapshot.html {
        let html_ns = NSString::from_str(html);
        let _ = pasteboard.setString_forType(&html_ns, html_type);
    }
    if let Some(string) = &snapshot.string {
        let string_ns = NSString::from_str(string);
        let _ = pasteboard.setString_forType(&string_ns, string_type);
    }
    true
}

/// Posts a synthetic Cmd+V key press to the HID event tap.
pub fn post_cmd_v() -> AppResult<()> {
    for key_down in [true, false] {
        // SAFETY: A null event source asks CoreGraphics for the default source; key code 9 is V.
        let event = unsafe { CGEventCreateKeyboardEvent(ptr::null(), KEYCODE_V, key_down) };
        if event.is_null() {
            return Err(AppError::Storage(
                "Could not synthesize the paste keystroke.".into(),
            ));
        }
        // SAFETY: `event` is a live event created just above; flags and tap constants are
        // CoreGraphics' documented values.
        unsafe {
            CGEventSetFlags(event, CG_EVENT_FLAG_MASK_COMMAND);
            CGEventPost(CG_HID_EVENT_TAP, event);
            CFRelease(event);
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryOutcome {
    Empty,
    Pasted { restored: bool },
    ClipboardFallback,
}

async fn on_main_thread<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce() -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let _ = tx.send(work());
    })
    .map_err(|err| AppError::Storage(format!("Could not reach the clipboard: {err}")))?;
    rx.await
        .map_err(|_| AppError::Storage(PASTEBOARD_ERROR.into()))?
}

pub(super) fn write_clipboard_fallback(pasteboard: &NSPasteboard, text: &str) -> AppResult<isize> {
    write_dictated_text(pasteboard, text)
}

/// Delivers dictated text: pastes it when Accessibility is granted and restores the user's
/// clipboard afterwards, or leaves it on the clipboard otherwise. Never prompts for Accessibility.
pub async fn deliver_text(
    app: &AppHandle,
    text: &str,
    accessibility_granted: bool,
) -> AppResult<DeliveryOutcome> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(DeliveryOutcome::Empty);
    }

    if !accessibility_granted {
        let owned = text.to_owned();
        on_main_thread(app, move || {
            let pasteboard = NSPasteboard::generalPasteboard();
            write_clipboard_fallback(&pasteboard, &owned)
        })
        .await?;
        return Ok(DeliveryOutcome::ClipboardFallback);
    }

    let owned = text.to_owned();
    let (snapshot, change_count) = on_main_thread(app, move || {
        let pasteboard = NSPasteboard::generalPasteboard();
        let snapshot = snapshot_pasteboard(&pasteboard);
        let change_count = write_dictated_text(&pasteboard, &owned)?;
        Ok((snapshot, change_count))
    })
    .await?;

    post_cmd_v()?;
    tokio::time::sleep(PASTE_RESTORE_DELAY).await;

    let restored = on_main_thread(app, move || {
        let pasteboard = NSPasteboard::generalPasteboard();
        Ok(restore_pasteboard_if_unchanged(
            &pasteboard,
            change_count,
            &snapshot,
        ))
    })
    .await?;
    Ok(DeliveryOutcome::Pasted { restored })
}
