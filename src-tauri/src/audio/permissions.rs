//! Microphone and system audio permission checks, prompts, and System Settings links.

use std::ffi::{CStr, c_void};
use std::process::Command;
use std::sync::OnceLock;

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_core_foundation::CFString;
use tokio::sync::oneshot;

use crate::contracts::{
    AppError, AppResult, BoxFuture, PermissionReport, PermissionState, PrivacyPane,
};

const TCC_PATH: &CStr = c"/System/Library/PrivateFrameworks/TCC.framework/TCC";
const RTLD_LAZY: i32 = 0x1;

type TccPreflightFn =
    unsafe extern "C" fn(service: *const CFString, options: *const c_void) -> isize;
type TccRequestFn = unsafe extern "C" fn(
    service: *const CFString,
    options: *const c_void,
    completion_handler: &block2::DynBlock<dyn Fn(Bool)>,
);

unsafe extern "C" {
    fn dlopen(filename: *const core::ffi::c_char, flags: core::ffi::c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const core::ffi::c_char) -> *mut c_void;
}

struct TccSymbols {
    preflight: TccPreflightFn,
    request: TccRequestFn,
    service_audio_capture: Option<*const CFString>,
}

// SAFETY: Function pointers and the immutable global `kTCCServiceAudioCapture` CFStringRef
// loaded from TCC.framework are valid for the lifetime of the process.
unsafe impl Send for TccSymbols {}
unsafe impl Sync for TccSymbols {}

fn load_tcc() -> Option<&'static TccSymbols> {
    static TCC: OnceLock<Option<TccSymbols>> = OnceLock::new();
    TCC.get_or_init(|| {
        // SAFETY: `TCC_PATH` is a valid NUL-terminated static C string. We intentionally do not
        // dlclose system frameworks so Objective-C/CF metadata remains valid.
        let handle = unsafe { dlopen(TCC_PATH.as_ptr(), RTLD_LAZY) };
        if handle.is_null() {
            return None;
        }
        // SAFETY: `handle` is non-null from `dlopen`; symbol names are valid static C strings.
        let preflight_ptr = unsafe { dlsym(handle, c"TCCAccessPreflight".as_ptr()) };
        let request_ptr = unsafe { dlsym(handle, c"TCCAccessRequest".as_ptr()) };
        if preflight_ptr.is_null() || request_ptr.is_null() {
            return None;
        }
        let service_ptr = unsafe { dlsym(handle, c"kTCCServiceAudioCapture".as_ptr()) };
        let service_audio_capture = if service_ptr.is_null() {
            None
        } else {
            // SAFETY: `kTCCServiceAudioCapture` is exported as a `const CFStringRef` global.
            let cf_ref = unsafe { *(service_ptr.cast::<*const CFString>()) };
            if cf_ref.is_null() { None } else { Some(cf_ref) }
        };

        // SAFETY: Verified non-null symbols matching TCC.framework's C signatures.
        let preflight: TccPreflightFn = unsafe { std::mem::transmute(preflight_ptr) };
        let request: TccRequestFn = unsafe { std::mem::transmute(request_ptr) };

        Some(TccSymbols {
            preflight,
            request,
            service_audio_capture,
        })
    })
    .as_ref()
}

fn with_audio_capture_service<R>(tcc: &TccSymbols, f: impl FnOnce(*const CFString) -> R) -> R {
    if let Some(service) = tcc.service_audio_capture {
        f(service)
    } else {
        let fallback = CFString::from_str("kTCCServiceAudioCapture");
        f(&*fallback)
    }
}

fn mic_permission() -> PermissionState {
    // SAFETY: `AVMediaTypeAudio` is a standard static AVFoundation constant.
    let Some(media_type) = (unsafe { AVMediaTypeAudio }) else {
        return PermissionState::Unknown;
    };
    // SAFETY: Passing the valid `AVMediaTypeAudio` media type constant.
    let status = unsafe { AVCaptureDevice::authorizationStatusForMediaType(media_type) };
    match status {
        AVAuthorizationStatus::Authorized => PermissionState::Granted,
        AVAuthorizationStatus::Denied | AVAuthorizationStatus::Restricted => {
            PermissionState::Denied
        }
        AVAuthorizationStatus::NotDetermined => PermissionState::NotDetermined,
        _ => PermissionState::Unknown,
    }
}

fn system_audio_permission() -> PermissionState {
    let Some(tcc) = load_tcc() else {
        return PermissionState::Unknown;
    };
    let result = with_audio_capture_service(tcc, |service| {
        // SAFETY: `service` is a valid CFStringRef and options may be null.
        unsafe { (tcc.preflight)(service, std::ptr::null()) }
    });
    match result {
        0 => PermissionState::Granted,
        1 => PermissionState::Denied,
        2 => PermissionState::NotDetermined,
        _ => PermissionState::Unknown,
    }
}

async fn prompt_mic_permission() -> AppResult<()> {
    let rx = {
        // SAFETY: `AVMediaTypeAudio` is a standard static AVFoundation constant.
        let Some(media_type) = (unsafe { AVMediaTypeAudio }) else {
            return Err(AppError::Audio("AVMediaTypeAudio is unavailable.".into()));
        };
        let (tx, rx) = oneshot::channel::<bool>();
        let tx_cell = std::sync::Mutex::new(Some(tx));
        let block = RcBlock::new(move |granted: Bool| {
            if let Ok(mut guard) = tx_cell.lock()
                && let Some(sender) = guard.take()
            {
                let _ = sender.send(granted.as_bool());
            }
        });
        // SAFETY: `media_type` is valid and `block` is copied/retained by ObjC runtime.
        unsafe {
            AVCaptureDevice::requestAccessForMediaType_completionHandler(media_type, &block);
        }
        rx
    };
    let _ = rx
        .await
        .map_err(|_| AppError::Audio("Microphone permission prompt did not complete.".into()))?;
    Ok(())
}

async fn request_system_audio_permission() -> AppResult<()> {
    let rx = {
        let Some(tcc) = load_tcc() else {
            return Ok(());
        };
        let (tx, rx) = oneshot::channel::<bool>();
        let tx_cell = std::sync::Mutex::new(Some(tx));
        let block = RcBlock::new(move |granted: Bool| {
            if let Ok(mut guard) = tx_cell.lock()
                && let Some(sender) = guard.take()
            {
                let _ = sender.send(granted.as_bool());
            }
        });
        with_audio_capture_service(tcc, |service| {
            // SAFETY: `service` is a valid CFStringRef, options may be null, and `block` is copied/retained.
            unsafe { (tcc.request)(service, std::ptr::null(), &block) };
        });
        rx
    };
    let _ = rx
        .await
        .map_err(|_| AppError::Audio("System audio permission prompt did not complete.".into()))?;
    Ok(())
}

pub fn permissions() -> PermissionReport {
    PermissionReport {
        microphone: mic_permission(),
        system_audio: system_audio_permission(),
    }
}

/// Requests microphone access only. Never prompts for system audio or Screen Recording.
pub fn request_mic_permission() -> BoxFuture<'static, AppResult<PermissionState>> {
    Box::pin(async move {
        if mic_permission() == PermissionState::NotDetermined {
            prompt_mic_permission().await?;
        }
        Ok(mic_permission())
    })
}

pub fn request_permissions() -> BoxFuture<'static, AppResult<PermissionReport>> {
    Box::pin(async move {
        let current = permissions();
        if current.microphone == PermissionState::NotDetermined {
            prompt_mic_permission().await?;
        }
        if current.system_audio == PermissionState::NotDetermined {
            request_system_audio_permission().await?;
        }
        Ok(permissions())
    })
}

pub fn open_privacy_settings(pane: PrivacyPane) -> AppResult<()> {
    let url = match pane {
        PrivacyPane::Microphone => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
        PrivacyPane::SystemAudio => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        PrivacyPane::Calendars => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars"
        }
        PrivacyPane::Accessibility => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
    };
    let status = Command::new("/usr/bin/open")
        .arg(url)
        .status()
        .map_err(|error| AppError::Audio(format!("Could not open System Settings: {error}")))?;
    if !status.success() {
        return Err(AppError::Audio(format!(
            "/usr/bin/open exited with status {status}"
        )));
    }
    Ok(())
}
