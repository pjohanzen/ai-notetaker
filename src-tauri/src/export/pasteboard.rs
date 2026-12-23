//! macOS `NSPasteboard` writer. Runs on the main thread for the general pasteboard, and accepts
//! any `&NSPasteboard` so tests can use a private pasteboard without touching the user's clipboard.

use objc2_app_kit::{NSPasteboard, NSPasteboardTypeHTML, NSPasteboardTypeString};
use objc2_foundation::NSString;
use tauri::AppHandle;

use crate::contracts::{AppError, AppResult};

const PASTEBOARD_ERROR: &str = "macOS did not accept the copy. Try again.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PasteboardPayload {
    Rich { html: String, plain: String },
    Plain(String),
}

/// Clears `pasteboard` once and writes every representation in `payload`. Fails if macOS refuses
/// any write so we never report a copy that did not happen.
pub(crate) fn write_to_pasteboard(
    pasteboard: &NSPasteboard,
    payload: &PasteboardPayload,
) -> AppResult<()> {
    pasteboard.clearContents();

    match payload {
        PasteboardPayload::Rich { html, plain } => {
            let html_ns = NSString::from_str(html);
            let plain_ns = NSString::from_str(plain);
            // SAFETY: `NSPasteboardTypeHTML` and `NSPasteboardTypeString` are constant AppKit
            // string globals linked from AppKit.framework.
            let html_ok = pasteboard.setString_forType(&html_ns, unsafe { NSPasteboardTypeHTML });
            let plain_ok =
                pasteboard.setString_forType(&plain_ns, unsafe { NSPasteboardTypeString });
            if !html_ok || !plain_ok {
                return Err(AppError::Storage(PASTEBOARD_ERROR.into()));
            }
        }
        PasteboardPayload::Plain(plain) => {
            let plain_ns = NSString::from_str(plain);
            // SAFETY: `NSPasteboardTypeString` is a constant AppKit string global.
            let plain_ok =
                pasteboard.setString_forType(&plain_ns, unsafe { NSPasteboardTypeString });
            if !plain_ok {
                return Err(AppError::Storage(PASTEBOARD_ERROR.into()));
            }
        }
    }

    Ok(())
}

/// Writes `payload` to `NSPasteboard::generalPasteboard()` on the main thread and awaits the
/// result from an async command.
pub(crate) async fn write_general_pasteboard(
    app: &AppHandle,
    payload: PasteboardPayload,
) -> AppResult<()> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        let pasteboard = NSPasteboard::generalPasteboard();
        let result = write_to_pasteboard(&pasteboard, &payload);
        let _ = tx.send(result);
    })
    .map_err(|err| AppError::Storage(format!("Could not reach the clipboard: {err}")))?;

    rx.await
        .map_err(|_| AppError::Storage(PASTEBOARD_ERROR.into()))?
}
