//! Passive Core Audio microphone-in-use listener and best-effort active app name lookup.
//!
//! Reads only `kAudioHardwarePropertyDefaultInputDevice` and
//! `kAudioDevicePropertyDeviceIsRunningSomewhere` (and Core Audio process objects for the
//! optional app name). Never starts capture, never touches `AVCaptureDevice`, and never
//! triggers a macOS permission prompt.
//!
//! Property listeners use `AudioObjectAddPropertyListenerBlock` on a private serial dispatch
//! queue. Each block owns only a clone of the driver's send closure and never blocks, so a
//! callback queued or running while a listener is removed touches nothing that is gone.

use std::ffi::c_void;
use std::ptr::{NonNull, null};
use std::sync::Arc;

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchRetained};
use objc2_app_kit::NSRunningApplication;
use objc2_core_audio::{
    AudioObjectAddPropertyListenerBlock, AudioObjectGetPropertyData,
    AudioObjectGetPropertyDataSize, AudioObjectID, AudioObjectPropertyAddress,
    AudioObjectRemovePropertyListenerBlock, kAudioDevicePropertyDeviceIsRunningSomewhere,
    kAudioHardwarePropertyDefaultInputDevice, kAudioHardwarePropertyProcessObjectList,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject,
    kAudioObjectUnknown, kAudioProcessPropertyBundleID, kAudioProcessPropertyIsRunningInput,
    kAudioProcessPropertyPID,
};
use objc2_core_foundation::{CFRetained, CFString};

use crate::contracts::{AppError, AppResult};

const SYSTEM_OBJECT: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;

/// Signals delivered from Core Audio listener blocks to the detection driver.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicSignal {
    DefaultDeviceChanged,
    RunningChanged,
}

/// Hands a signal to the driver. Must not block: it runs on Core Audio's dispatch queue.
pub type SignalSink = Arc<dyn Fn(MicSignal) + Send + Sync>;

type ListenerBlock = RcBlock<dyn Fn(u32, NonNull<AudioObjectPropertyAddress>)>;

struct RegisteredListener {
    object_id: AudioObjectID,
    address: AudioObjectPropertyAddress,
    /// The same block is passed to remove: Core Audio matches listeners by block pointer.
    block: ListenerBlock,
}

/// Watches the default input device and its `DeviceIsRunningSomewhere` flag.
///
/// Dropping it removes both Core Audio listeners before the private queue is released.
pub struct MicMonitor {
    queue: DispatchRetained<DispatchQueue>,
    sink: SignalSink,
    default_listener: RegisteredListener,
    device_listener: Option<RegisteredListener>,
    current_device: Option<AudioObjectID>,
}

impl MicMonitor {
    /// Installs the default-input-device listener and, if a default input device exists,
    /// attaches the running-state listener to it. Returns the monitor and the initial
    /// microphone-running state (`false` when no input device is present).
    pub fn start(sink: SignalSink) -> AppResult<(Self, bool)> {
        // No attribute: a serial queue, so signals arrive in order.
        let queue = DispatchQueue::new("com.ainotetaker.detect.mic", None);
        let default_listener = add_listener(
            SYSTEM_OBJECT,
            global_address(kAudioHardwarePropertyDefaultInputDevice),
            &queue,
            &sink,
            MicSignal::DefaultDeviceChanged,
        )?;

        let mut monitor = Self {
            queue,
            sink,
            default_listener,
            device_listener: None,
            current_device: None,
        };
        let running = monitor.rebind_default_input_device();
        Ok((monitor, running))
    }

    /// Re-reads the default input device, moves the running listener if the device changed,
    /// and returns whether the current default input device is running somewhere.
    pub fn rebind_default_input_device(&mut self) -> bool {
        let next_device = default_input_device();
        if next_device != self.current_device {
            if let Some(old) = self.device_listener.take() {
                remove_listener(&old, &self.queue);
            }
            self.current_device = next_device;
            if let Some(device_id) = next_device {
                match add_listener(
                    device_id,
                    global_address(kAudioDevicePropertyDeviceIsRunningSomewhere),
                    &self.queue,
                    &self.sink,
                    MicSignal::RunningChanged,
                ) {
                    Ok(listener) => self.device_listener = Some(listener),
                    Err(_) => {
                        // The device went away mid-switch. The default-device listener stays, and
                        // the next change binds again; until then the microphone counts as idle.
                        self.current_device = None;
                        return false;
                    }
                }
            }
        }
        self.is_running()
    }

    /// Reads whether the current default input device is running somewhere.
    pub fn is_running(&self) -> bool {
        self.current_device.is_some_and(is_device_running_somewhere)
    }
}

impl Drop for MicMonitor {
    fn drop(&mut self) {
        if let Some(listener) = self.device_listener.take() {
            remove_listener(&listener, &self.queue);
        }
        remove_listener(&self.default_listener, &self.queue);
    }
}

fn global_address(selector: u32) -> AudioObjectPropertyAddress {
    AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    }
}

fn add_listener(
    object_id: AudioObjectID,
    address: AudioObjectPropertyAddress,
    queue: &DispatchQueue,
    sink: &SignalSink,
    signal: MicSignal,
) -> AppResult<RegisteredListener> {
    let sink = Arc::clone(sink);
    let block: ListenerBlock = RcBlock::new(
        move |_count: u32, _addresses: NonNull<AudioObjectPropertyAddress>| sink(signal),
    );
    // SAFETY: `address` outlives the call, `queue` is a live serial queue, and Core Audio
    // copies the block, keeping it until `AudioObjectRemovePropertyListenerBlock`.
    let status = unsafe {
        AudioObjectAddPropertyListenerBlock(
            object_id,
            NonNull::from(&address),
            Some(queue),
            RcBlock::as_ptr(&block),
        )
    };
    if status != 0 {
        return Err(AppError::Audio(format!(
            "Could not listen for microphone use (OSStatus {status})."
        )));
    }
    Ok(RegisteredListener {
        object_id,
        address,
        block,
    })
}

fn remove_listener(listener: &RegisteredListener, queue: &DispatchQueue) {
    // SAFETY: the object, address, queue and block registered by `add_listener`. A device that
    // was unplugged is already gone, so its error is ignored.
    let _ = unsafe {
        AudioObjectRemovePropertyListenerBlock(
            listener.object_id,
            NonNull::from(&listener.address),
            Some(queue),
            RcBlock::as_ptr(&listener.block),
        )
    };
}

fn default_input_device() -> Option<AudioObjectID> {
    let addr = global_address(kAudioHardwarePropertyDefaultInputDevice);
    let mut device_id: AudioObjectID = kAudioObjectUnknown;
    let mut size = size_of::<AudioObjectID>() as u32;
    // SAFETY: Valid address and properly sized output buffer.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut device_id).cast::<c_void>(),
        )
    };
    if status == 0 && device_id != kAudioObjectUnknown {
        Some(device_id)
    } else {
        None
    }
}

fn is_device_running_somewhere(device_id: AudioObjectID) -> bool {
    if device_id == kAudioObjectUnknown {
        return false;
    }
    let addr = global_address(kAudioDevicePropertyDeviceIsRunningSomewhere);
    let mut running: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: Valid address and properly sized output buffer.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut running).cast::<c_void>(),
        )
    };
    status == 0 && running != 0
}

/// Best-effort localized name of another app currently using audio input.
///
/// Skips this app's own PID and processes without a bundle ID (system daemons such as
/// `historicalaudiod` report input running with no bundle ID). Returns `None` on any failure.
pub fn active_input_app_name() -> Option<String> {
    let my_pid = std::process::id() as i32;
    let list_addr = global_address(kAudioHardwarePropertyProcessObjectList);
    let mut size: u32 = 0;
    // SAFETY: Querying byte size of the Core Audio process object list.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            SYSTEM_OBJECT,
            NonNull::from(&list_addr),
            0,
            null(),
            NonNull::from(&mut size),
        )
    };
    if status != 0 || size == 0 {
        return None;
    }
    let count = (size as usize) / size_of::<AudioObjectID>();
    if count == 0 {
        return None;
    }
    let mut objects = vec![kAudioObjectUnknown; count];
    // SAFETY: `objects` has room for `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            NonNull::from(&list_addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new(objects.as_mut_ptr())?.cast::<c_void>(),
        )
    };
    if status != 0 {
        return None;
    }
    let actual = (size as usize) / size_of::<AudioObjectID>();
    for &proc_obj in objects.iter().take(actual) {
        if proc_obj == kAudioObjectUnknown || !process_is_running_input(proc_obj) {
            continue;
        }
        let Some(pid) = process_pid(proc_obj) else {
            continue;
        };
        if pid <= 0 || pid == my_pid {
            continue;
        }
        if !process_has_bundle_id(proc_obj) {
            continue;
        }
        if let Some(app) = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
            && let Some(name) = app.localizedName()
        {
            let name = name.to_string();
            if !name.trim().is_empty() {
                return Some(name);
            }
        }
    }
    None
}

fn process_is_running_input(proc_obj: AudioObjectID) -> bool {
    let addr = global_address(kAudioProcessPropertyIsRunningInput);
    let mut running: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: Valid address and properly sized `u32` output buffer.
    let status = unsafe {
        AudioObjectGetPropertyData(
            proc_obj,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut running).cast::<c_void>(),
        )
    };
    status == 0 && running != 0
}

fn process_pid(proc_obj: AudioObjectID) -> Option<i32> {
    let addr = global_address(kAudioProcessPropertyPID);
    let mut pid: i32 = 0;
    let mut size = size_of::<i32>() as u32;
    // SAFETY: Valid address and properly sized `pid_t` (`i32`) output buffer.
    let status = unsafe {
        AudioObjectGetPropertyData(
            proc_obj,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut pid).cast::<c_void>(),
        )
    };
    (status == 0).then_some(pid)
}

fn process_has_bundle_id(proc_obj: AudioObjectID) -> bool {
    let addr = global_address(kAudioProcessPropertyBundleID);
    let mut cf_ptr: *const CFString = null();
    let mut size = size_of::<*const CFString>() as u32;
    // SAFETY: Core Audio writes a +1 retained `CFStringRef` into `cf_ptr` on success.
    let status = unsafe {
        AudioObjectGetPropertyData(
            proc_obj,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut cf_ptr).cast::<c_void>(),
        )
    };
    if status != 0 {
        return false;
    }
    let Some(nn) = NonNull::new(cf_ptr.cast_mut()) else {
        return false;
    };
    // SAFETY: Follows Core Audio's Create/Copy rule for CFString properties.
    let bundle_id = unsafe { CFRetained::from_raw(nn) };
    !bundle_id.to_string().trim().is_empty()
}
