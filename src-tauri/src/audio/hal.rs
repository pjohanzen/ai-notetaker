//! Core Audio HAL wrappers: device queries, private process tap + aggregate device,
//! real-time-safe IOProc, and default-device change listeners.

use std::cell::UnsafeCell;
use std::ffi::c_void;
use std::ptr::{NonNull, addr_of, null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};

use objc2::AnyThread;
use objc2_core_audio::{
    AudioConvertHostTimeToNanos, AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID,
    AudioDeviceIOProcID, AudioDeviceStart, AudioDeviceStop, AudioGetCurrentHostTime,
    AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap,
    AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap,
    AudioObjectAddPropertyListener, AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize,
    AudioObjectID, AudioObjectPropertyAddress, AudioObjectRemovePropertyListener, CATapDescription,
    CATapMuteBehavior, kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceIsStackedKey,
    kAudioAggregateDeviceMainSubDeviceKey, kAudioAggregateDeviceNameKey,
    kAudioAggregateDeviceSubDeviceListKey, kAudioAggregateDeviceTapAutoStartKey,
    kAudioAggregateDeviceTapListKey, kAudioAggregateDeviceUIDKey,
    kAudioDevicePropertyDeviceIsRunningSomewhere, kAudioDevicePropertyDeviceUID,
    kAudioDevicePropertyStreams, kAudioHardwarePropertyDefaultInputDevice,
    kAudioHardwarePropertyDefaultOutputDevice, kAudioHardwarePropertyTranslatePIDToProcessObject,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyName, kAudioObjectPropertyScopeGlobal,
    kAudioObjectPropertyScopeInput, kAudioObjectSystemObject, kAudioObjectUnknown,
    kAudioStreamPropertyVirtualFormat, kAudioSubDeviceUIDKey, kAudioSubTapDriftCompensationKey,
    kAudioSubTapUIDKey, kAudioTapPropertyFormat,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, AudioTimeStampFlags,
    kAudioFormatFlagIsBigEndian, kAudioFormatFlagIsFloat, kAudioFormatFlagIsNonInterleaved,
    kAudioFormatFlagIsSignedInteger, kAudioFormatLinearPCM,
};
use objc2_core_foundation::{CFArray, CFBoolean, CFDictionary, CFRetained, CFString, CFType};
use objc2_foundation::{NSArray, NSNumber, NSString};

use crate::audio::dsp::{
    AudioBufferView, RawPcmFormat, RingConsumer, RingProducer, create_track_ring,
};
use crate::contracts::{AppError, AppResult};

const SYSTEM_OBJECT: AudioObjectID = kAudioObjectSystemObject as AudioObjectID;
const MAX_STACK_BUFFERS: usize = 16;

pub fn check_status(call: &str, status: i32) -> AppResult<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(AppError::Audio(format!("{call} failed: OSStatus {status}")))
    }
}

pub fn current_host_time_ns() -> u64 {
    // SAFETY: Pure clock query with no preconditions.
    unsafe { AudioConvertHostTimeToNanos(AudioGetCurrentHostTime()) }
}

pub fn default_input_device() -> AppResult<AudioObjectID> {
    default_device(
        kAudioHardwarePropertyDefaultInputDevice,
        "default input device",
    )
}

pub fn default_output_device() -> AppResult<AudioObjectID> {
    default_device(
        kAudioHardwarePropertyDefaultOutputDevice,
        "default output device",
    )
}

/// The user-facing name of an audio device, for the health report.
pub fn device_name(device_id: AudioObjectID) -> AppResult<String> {
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioObjectPropertyName,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut name_ptr: *const CFString = null();
    let mut size = size_of::<*const CFString>() as u32;
    // SAFETY: Core Audio writes a +1 retained CFStringRef into `name_ptr` on success.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut name_ptr).cast::<c_void>(),
        )
    };
    check_status("AudioObjectGetPropertyData(DeviceName)", status)?;
    let nn = NonNull::new(name_ptr.cast_mut())
        .ok_or_else(|| AppError::Audio("Device name was null.".into()))?;
    // SAFETY: Core Audio follows the Create/Copy rule for `kAudioObjectPropertyName`.
    let name = unsafe { CFRetained::from_raw(nn) };
    Ok(name.to_string())
}

/// The default input and output device names, when each device can be queried.
pub fn default_device_names() -> (Option<String>, Option<String>) {
    let input = default_input_device()
        .ok()
        .and_then(|device_id| device_name(device_id).ok());
    let output = default_output_device()
        .ok()
        .and_then(|device_id| device_name(device_id).ok());
    (input, output)
}

fn default_device(selector: u32, label: &str) -> AppResult<AudioObjectID> {
    let addr = AudioObjectPropertyAddress {
        mSelector: selector,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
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
    check_status(&format!("AudioObjectGetPropertyData({label})"), status)?;
    if device_id == kAudioObjectUnknown {
        return Err(AppError::Audio(format!("No {label} is available.")));
    }
    Ok(device_id)
}

pub fn is_device_running_somewhere(device_id: AudioObjectID) -> bool {
    if device_id == kAudioObjectUnknown {
        return false;
    }
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioDevicePropertyDeviceIsRunningSomewhere,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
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

pub fn device_uid(device_id: AudioObjectID) -> AppResult<CFRetained<CFString>> {
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioDevicePropertyDeviceUID,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut uid_ptr: *const CFString = null();
    let mut size = size_of::<*const CFString>() as u32;
    // SAFETY: Core Audio writes a +1 retained CFStringRef into `uid_ptr` on success.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut uid_ptr).cast::<c_void>(),
        )
    };
    check_status("AudioObjectGetPropertyData(DeviceUID)", status)?;
    let nn = NonNull::new(uid_ptr.cast_mut())
        .ok_or_else(|| AppError::Audio("Device UID was null.".into()))?;
    // SAFETY: Core Audio follows the Create/Copy rule for `kAudioDevicePropertyDeviceUID`.
    Ok(unsafe { CFRetained::from_raw(nn) })
}

fn translate_pid_to_process_object(pid: i32) -> AppResult<AudioObjectID> {
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioHardwarePropertyTranslatePIDToProcessObject,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut process_obj: AudioObjectID = kAudioObjectUnknown;
    let mut size = size_of::<AudioObjectID>() as u32;
    // SAFETY: Qualifier is a valid `pid_t` (`i32`); output is an `AudioObjectID`.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            NonNull::from(&addr),
            size_of::<i32>() as u32,
            (&pid as *const i32).cast::<c_void>(),
            NonNull::from(&mut size),
            NonNull::from(&mut process_obj).cast::<c_void>(),
        )
    };
    check_status(
        "AudioObjectGetPropertyData(TranslatePIDToProcessObject)",
        status,
    )?;
    if process_obj == kAudioObjectUnknown {
        return Err(AppError::Audio(
            "Could not translate current process PID to a Core Audio process object.".into(),
        ));
    }
    Ok(process_obj)
}

fn zero_asbd() -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: 0.0,
        mFormatID: 0,
        mFormatFlags: 0,
        mBytesPerPacket: 0,
        mFramesPerPacket: 0,
        mBytesPerFrame: 0,
        mChannelsPerFrame: 0,
        mBitsPerChannel: 0,
        mReserved: 0,
    }
}

fn read_tap_format(tap_id: AudioObjectID) -> AppResult<AudioStreamBasicDescription> {
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioTapPropertyFormat,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut asbd = zero_asbd();
    let mut size = size_of::<AudioStreamBasicDescription>() as u32;
    // SAFETY: Valid address and properly sized ASBD output buffer.
    let status = unsafe {
        AudioObjectGetPropertyData(
            tap_id,
            NonNull::from(&addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::from(&mut asbd).cast::<c_void>(),
        )
    };
    check_status("AudioObjectGetPropertyData(TapFormat)", status)?;
    Ok(asbd)
}

fn read_device_input_format(device_id: AudioObjectID) -> AppResult<AudioStreamBasicDescription> {
    let streams_addr = AudioObjectPropertyAddress {
        mSelector: kAudioDevicePropertyStreams,
        mScope: kAudioObjectPropertyScopeInput,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut size: u32 = 0;
    // SAFETY: Querying byte size of the device's input stream array.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            device_id,
            NonNull::from(&streams_addr),
            0,
            null(),
            NonNull::from(&mut size),
        )
    };
    check_status("AudioObjectGetPropertyDataSize(InputStreams)", status)?;
    let count = (size as usize) / size_of::<AudioObjectID>();
    if count == 0 {
        return Err(AppError::Audio(
            "Audio device exposes no input streams.".into(),
        ));
    }
    let mut streams = vec![kAudioObjectUnknown; count];
    // SAFETY: `streams` is allocated with `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            device_id,
            NonNull::from(&streams_addr),
            0,
            null(),
            NonNull::from(&mut size),
            NonNull::new(streams.as_mut_ptr())
                .ok_or_else(|| AppError::Audio("Stream list pointer was null.".into()))?
                .cast::<c_void>(),
        )
    };
    check_status("AudioObjectGetPropertyData(InputStreams)", status)?;

    let fmt_addr = AudioObjectPropertyAddress {
        mSelector: kAudioStreamPropertyVirtualFormat,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut asbd = zero_asbd();
    let mut fmt_size = size_of::<AudioStreamBasicDescription>() as u32;
    // SAFETY: Querying the virtual format of the first input stream.
    let status = unsafe {
        AudioObjectGetPropertyData(
            streams[0],
            NonNull::from(&fmt_addr),
            0,
            null(),
            NonNull::from(&mut fmt_size),
            NonNull::from(&mut asbd).cast::<c_void>(),
        )
    };
    check_status("AudioObjectGetPropertyData(StreamVirtualFormat)", status)?;
    Ok(asbd)
}

pub fn asbd_to_raw_pcm(asbd: &AudioStreamBasicDescription) -> AppResult<RawPcmFormat> {
    if asbd.mFormatID != kAudioFormatLinearPCM {
        return Err(AppError::Audio(format!(
            "Unsupported non-PCM audio format: 0x{:08x}",
            asbd.mFormatID
        )));
    }
    let fmt = RawPcmFormat {
        sample_rate: asbd.mSampleRate,
        channels: asbd.mChannelsPerFrame,
        bits_per_channel: asbd.mBitsPerChannel,
        bytes_per_frame: asbd.mBytesPerFrame,
        is_float: (asbd.mFormatFlags & kAudioFormatFlagIsFloat) != 0,
        is_signed_int: (asbd.mFormatFlags & kAudioFormatFlagIsSignedInteger) != 0,
        is_big_endian: (asbd.mFormatFlags & kAudioFormatFlagIsBigEndian) != 0,
        is_non_interleaved: (asbd.mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0,
    };
    if !fmt.is_supported() {
        return Err(AppError::Audio(format!(
            "Unsupported PCM format: {} Hz, {} ch, {} bit, float={}, signed={}, flags=0x{:x}",
            asbd.mSampleRate,
            asbd.mChannelsPerFrame,
            asbd.mBitsPerChannel,
            fmt.is_float,
            fmt.is_signed_int,
            asbd.mFormatFlags
        )));
    }
    Ok(fmt)
}

/// Real-time context passed to Core Audio's IOProc callback.
/// Freed only after `AudioDeviceStop` and `AudioDeviceDestroyIOProcID` return.
struct IoContext {
    producer: UnsafeCell<RingProducer>,
    format: RawPcmFormat,
}

/// Real-time HAL IOProc: NO allocations, NO locks, NO logging, NO ObjC messages, NO channels.
unsafe extern "C-unwind" fn io_proc(
    _in_device: AudioObjectID,
    _in_now: NonNull<AudioTimeStamp>,
    in_input_data: NonNull<AudioBufferList>,
    in_input_time: NonNull<AudioTimeStamp>,
    _out_output_data: NonNull<AudioBufferList>,
    _in_output_time: NonNull<AudioTimeStamp>,
    in_client_data: *mut c_void,
) -> i32 {
    if in_client_data.is_null() {
        return 0;
    }
    // SAFETY: `in_client_data` points to `IoContext` owned by `OwnedIoProc`, which outlives
    // the IOProc callback. Core Audio serializes invocations of a single IOProcID.
    let ctx = unsafe { &mut *(in_client_data.cast::<IoContext>()) };
    let producer = unsafe { &mut *ctx.producer.get() };

    // SAFETY: Reading `AudioTimeStamp` fields supplied by Core Audio.
    let ts = unsafe { in_input_time.as_ptr().read() };
    let host_time_ns = if ts.mFlags.contains(AudioTimeStampFlags::HostTimeValid) {
        unsafe { AudioConvertHostTimeToNanos(ts.mHostTime) }
    } else {
        unsafe { AudioConvertHostTimeToNanos(AudioGetCurrentHostTime()) }
    };

    // SAFETY: Walk the flexible-array `mBuffers` through raw pointers derived from `in_input_data`
    // so provenance covers all `mNumberBuffers` entries.
    let abl_ptr = in_input_data.as_ptr();
    let num_buffers = unsafe { addr_of!((*abl_ptr).mNumberBuffers).read() } as usize;
    if num_buffers == 0 {
        return 0;
    }
    let count = num_buffers.min(MAX_STACK_BUFFERS);
    let buffers_ptr = unsafe { addr_of!((*abl_ptr).mBuffers).cast::<AudioBuffer>() };
    let mut views = [AudioBufferView {
        channels: 0,
        data: &[],
    }; MAX_STACK_BUFFERS];

    for (i, view) in views.iter_mut().enumerate().take(count) {
        let buf = unsafe { buffers_ptr.add(i).read() };
        if buf.mData.is_null() || buf.mDataByteSize == 0 {
            continue;
        }
        // SAFETY: Core Audio guarantees `mData` is valid for `mDataByteSize` bytes for the
        // duration of the IOProc call.
        let data = unsafe {
            std::slice::from_raw_parts(buf.mData.cast::<u8>(), buf.mDataByteSize as usize)
        };
        *view = AudioBufferView {
            channels: buf.mNumberChannels,
            data,
        };
    }

    producer.push_buffers(&views[..count], &ctx.format, host_time_ns);
    0
}

/// Owns a started Core Audio IOProc and its `IoContext`. Tears down cleanly on `Drop`.
struct OwnedIoProc {
    device_id: AudioObjectID,
    proc_id: AudioDeviceIOProcID,
    started: bool,
    ctx_ptr: *mut IoContext,
}

// SAFETY: `OwnedIoProc` is only manipulated from the creating thread or capture worker thread;
// Core Audio synchronizes stopping/destroying the IOProc.
unsafe impl Send for OwnedIoProc {}

impl OwnedIoProc {
    fn start(
        device_id: AudioObjectID,
        format: RawPcmFormat,
        producer: RingProducer,
    ) -> AppResult<Self> {
        let ctx_ptr = Box::into_raw(Box::new(IoContext {
            producer: UnsafeCell::new(producer),
            format,
        }));
        let mut proc_id: AudioDeviceIOProcID = None;
        // SAFETY: `ctx_ptr` remains valid until after `AudioDeviceDestroyIOProcID` returns.
        let create_status = unsafe {
            AudioDeviceCreateIOProcID(
                device_id,
                Some(io_proc),
                ctx_ptr.cast::<c_void>(),
                NonNull::from(&mut proc_id),
            )
        };
        if create_status != 0 {
            // SAFETY: IOProc was never registered, so `ctx_ptr` is uniquely owned here.
            unsafe {
                drop(Box::from_raw(ctx_ptr));
            }
            return Err(AppError::Audio(format!(
                "AudioDeviceCreateIOProcID failed: OSStatus {create_status}"
            )));
        }

        let mut owned = Self {
            device_id,
            proc_id,
            started: false,
            ctx_ptr,
        };

        // SAFETY: `proc_id` was just created for `device_id`.
        let start_status = unsafe { AudioDeviceStart(device_id, owned.proc_id) };
        check_status("AudioDeviceStart", start_status)?;
        owned.started = true;
        Ok(owned)
    }
    fn stop_io(&mut self) {
        if self.started {
            // SAFETY: Stopping waits for any in-flight IOProc callback to finish.
            unsafe {
                let _ = AudioDeviceStop(self.device_id, self.proc_id);
            }
            self.started = false;
        }
    }
}

impl Drop for OwnedIoProc {
    fn drop(&mut self) {
        self.stop_io();
        if self.proc_id.is_some() {
            // SAFETY: Destroying removes the callback before `ctx_ptr` is freed.
            unsafe {
                let _ = AudioDeviceDestroyIOProcID(self.device_id, self.proc_id);
            }
            self.proc_id = None;
        }
        if !self.ctx_ptr.is_null() {
            let ptr = self.ctx_ptr;
            self.ctx_ptr = null_mut();
            // SAFETY: IOProc has been stopped and destroyed, so nothing can dereference `ptr`.
            unsafe {
                drop(Box::from_raw(ptr));
            }
        }
    }
}

/// RAII guard for a Core Audio process tap.
struct OwnedTap {
    tap_id: AudioObjectID,
}

impl Drop for OwnedTap {
    fn drop(&mut self) {
        if self.tap_id != kAudioObjectUnknown {
            let id = self.tap_id;
            self.tap_id = kAudioObjectUnknown;
            // SAFETY: Valid tap ID created by `AudioHardwareCreateProcessTap`.
            unsafe {
                let _ = AudioHardwareDestroyProcessTap(id);
            }
        }
    }
}

/// RAII guard for a Core Audio private aggregate device.
struct OwnedAggregateDevice {
    device_id: AudioObjectID,
}

impl Drop for OwnedAggregateDevice {
    fn drop(&mut self) {
        if self.device_id != kAudioObjectUnknown {
            let id = self.device_id;
            self.device_id = kAudioObjectUnknown;
            // SAFETY: Valid aggregate device ID created by `AudioHardwareCreateAggregateDevice`.
            unsafe {
                let _ = AudioHardwareDestroyAggregateDevice(id);
            }
        }
    }
}

/// Microphone input capture source (`Track::Me`).
pub struct MicSource {
    _io_proc: OwnedIoProc,
    pub format: RawPcmFormat,
    pub consumer: RingConsumer,
}

impl MicSource {
    pub fn open() -> AppResult<Self> {
        let device_id = default_input_device()?;
        let asbd = read_device_input_format(device_id)?;
        let format = asbd_to_raw_pcm(&asbd)?;
        let (producer, consumer) = create_track_ring(format.sample_rate, format.channels, 1.5);
        let io_proc = OwnedIoProc::start(device_id, format, producer)?;
        Ok(Self {
            _io_proc: io_proc,
            format,
            consumer,
        })
    }

    pub fn stop_io(&mut self) {
        self._io_proc.stop_io();
    }
}

/// System audio process-tap capture source (`Track::Others`).
/// Field order guarantees reverse teardown: IOProc -> AggregateDevice -> Tap.
pub struct SystemTapSource {
    _io_proc: OwnedIoProc,
    _aggregate: OwnedAggregateDevice,
    _tap: OwnedTap,
    pub output_device_id: AudioObjectID,
    pub format: RawPcmFormat,
    pub consumer: RingConsumer,
}

impl SystemTapSource {
    pub fn open() -> AppResult<Self> {
        let output_device_id = default_output_device()?;
        let output_uid = device_uid(output_device_id)?;
        let my_process_obj = translate_pid_to_process_object(std::process::id() as i32)?;

        let exclude_num = NSNumber::numberWithUnsignedInt(my_process_obj);
        let exclude_array = NSArray::arrayWithObject(&*exclude_num);
        let tap_name = NSString::from_str("AI Notetaker System Audio");

        // SAFETY: Valid allocated `CATapDescription` initialized with an array of NSNumber
        // process object IDs to exclude from the global stereo mix.
        let desc = unsafe {
            let desc = CATapDescription::initStereoGlobalTapButExcludeProcesses(
                CATapDescription::alloc(),
                &exclude_array,
            );
            desc.setPrivate(true);
            desc.setMuteBehavior(CATapMuteBehavior::Unmuted);
            desc.setName(&tap_name);
            desc
        };

        let tap_uuid_str = unsafe { desc.UUID() }.UUIDString().to_string();
        let mut tap_id: AudioObjectID = kAudioObjectUnknown;
        // SAFETY: Valid `CATapDescription` and output `AudioObjectID`.
        let status = unsafe { AudioHardwareCreateProcessTap(Some(&desc), &mut tap_id) };
        check_status("AudioHardwareCreateProcessTap", status)?;
        if tap_id == kAudioObjectUnknown {
            return Err(AppError::Audio(
                "AudioHardwareCreateProcessTap returned kAudioObjectUnknown.".into(),
            ));
        }
        let tap = OwnedTap { tap_id };

        let agg_dict = build_aggregate_dictionary(&output_uid, &tap_uuid_str);
        let mut agg_id: AudioObjectID = kAudioObjectUnknown;
        // SAFETY: Valid CFDictionary matching Core Audio's aggregate device schema.
        let agg_status = unsafe {
            AudioHardwareCreateAggregateDevice(agg_dict.as_opaque(), NonNull::from(&mut agg_id))
        };
        check_status("AudioHardwareCreateAggregateDevice", agg_status)?;
        if agg_id == kAudioObjectUnknown {
            return Err(AppError::Audio(
                "AudioHardwareCreateAggregateDevice returned kAudioObjectUnknown.".into(),
            ));
        }
        let aggregate = OwnedAggregateDevice { device_id: agg_id };

        // Read the aggregate device's actual input format; fall back to the tap's format if needed.
        let asbd = read_device_input_format(agg_id).or_else(|_| read_tap_format(tap.tap_id))?;
        let format = asbd_to_raw_pcm(&asbd)?;

        let (producer, consumer) = create_track_ring(format.sample_rate, format.channels, 1.5);
        let io_proc = OwnedIoProc::start(agg_id, format, producer)?;

        Ok(Self {
            _io_proc: io_proc,
            _aggregate: aggregate,
            _tap: tap,
            output_device_id,
            format,
            consumer,
        })
    }

    pub fn stop_io(&mut self) {
        self._io_proc.stop_io();
    }
}

fn build_aggregate_dictionary(
    output_uid: &CFString,
    tap_uuid: &str,
) -> CFRetained<CFDictionary<CFString, CFType>> {
    let agg_uid = CFString::from_str(&uuid::Uuid::new_v4().to_string());
    let agg_name = CFString::from_str("AI Notetaker System Audio Aggregate");
    let tap_uid_cf = CFString::from_str(tap_uuid);

    let sub_device_uid_key = CFString::from_str(kAudioSubDeviceUIDKey.to_str().unwrap_or("uid"));
    let sub_device_dict = CFDictionary::<CFString, CFType>::from_slices(
        &[&*sub_device_uid_key],
        &[output_uid.as_ref()],
    );
    let sub_device_list = CFArray::<CFType>::from_objects(&[sub_device_dict.as_ref()]);

    let sub_tap_uid_key = CFString::from_str(kAudioSubTapUIDKey.to_str().unwrap_or("uid"));
    let sub_tap_drift_key =
        CFString::from_str(kAudioSubTapDriftCompensationKey.to_str().unwrap_or("drift"));
    let drift_true = CFBoolean::new(true);
    let sub_tap_dict = CFDictionary::<CFString, CFType>::from_slices(
        &[&*sub_tap_uid_key, &*sub_tap_drift_key],
        &[tap_uid_cf.as_ref(), drift_true.as_ref()],
    );
    let tap_list = CFArray::<CFType>::from_objects(&[sub_tap_dict.as_ref()]);

    let key_uid = CFString::from_str(kAudioAggregateDeviceUIDKey.to_str().unwrap_or("uid"));
    let key_name = CFString::from_str(kAudioAggregateDeviceNameKey.to_str().unwrap_or("name"));
    let key_main = CFString::from_str(
        kAudioAggregateDeviceMainSubDeviceKey
            .to_str()
            .unwrap_or("master"),
    );
    let key_sub_devices = CFString::from_str(
        kAudioAggregateDeviceSubDeviceListKey
            .to_str()
            .unwrap_or("subdevices"),
    );
    let key_taps = CFString::from_str(kAudioAggregateDeviceTapListKey.to_str().unwrap_or("taps"));
    let key_private = CFString::from_str(
        kAudioAggregateDeviceIsPrivateKey
            .to_str()
            .unwrap_or("private"),
    );
    let key_stacked = CFString::from_str(
        kAudioAggregateDeviceIsStackedKey
            .to_str()
            .unwrap_or("stacked"),
    );
    let key_auto_start = CFString::from_str(
        kAudioAggregateDeviceTapAutoStartKey
            .to_str()
            .unwrap_or("tapautostart"),
    );

    let bool_true = CFBoolean::new(true);
    let bool_false = CFBoolean::new(false);

    CFDictionary::from_slices(
        &[
            &*key_uid,
            &*key_name,
            &*key_main,
            &*key_sub_devices,
            &*key_taps,
            &*key_private,
            &*key_stacked,
            &*key_auto_start,
        ],
        &[
            agg_uid.as_ref(),
            agg_name.as_ref(),
            output_uid.as_ref(),
            sub_device_list.as_ref(),
            tap_list.as_ref(),
            bool_true.as_ref(),
            bool_false.as_ref(),
            bool_true.as_ref(),
        ],
    )
}

struct DeviceListenerFlags {
    mic_changed: AtomicBool,
    sys_changed: AtomicBool,
}

unsafe extern "C-unwind" fn device_listener_proc(
    _in_object_id: AudioObjectID,
    in_number_addresses: u32,
    in_addresses: NonNull<AudioObjectPropertyAddress>,
    in_client_data: *mut c_void,
) -> i32 {
    if in_client_data.is_null() {
        return 0;
    }
    // SAFETY: `in_client_data` remains alive until listeners are removed in `Drop`.
    let flags = unsafe { &*(in_client_data.cast::<DeviceListenerFlags>()) };
    // SAFETY: Core Audio passes `in_number_addresses` valid addresses.
    let addrs =
        unsafe { std::slice::from_raw_parts(in_addresses.as_ptr(), in_number_addresses as usize) };
    for addr in addrs {
        if addr.mSelector == kAudioHardwarePropertyDefaultInputDevice {
            flags.mic_changed.store(true, Ordering::Release);
        } else if addr.mSelector == kAudioHardwarePropertyDefaultOutputDevice {
            flags.sys_changed.store(true, Ordering::Release);
        }
    }
    0
}

/// Watches for default input and output device changes using lock-free atomic flags.
pub struct DefaultDeviceListener {
    flags_ptr: *mut DeviceListenerFlags,
    mic_registered: bool,
    sys_registered: bool,
}

// SAFETY: `flags_ptr` points to atomic flags and listeners are removed before drop.
unsafe impl Send for DefaultDeviceListener {}

impl DefaultDeviceListener {
    pub fn register() -> AppResult<Self> {
        let flags_ptr = Box::into_raw(Box::new(DeviceListenerFlags {
            mic_changed: AtomicBool::new(false),
            sys_changed: AtomicBool::new(false),
        }));
        let mut listener = Self {
            flags_ptr,
            mic_registered: false,
            sys_registered: false,
        };

        let mic_addr = AudioObjectPropertyAddress {
            mSelector: kAudioHardwarePropertyDefaultInputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        // SAFETY: Valid address and `flags_ptr` outlives listener registration.
        let status = unsafe {
            AudioObjectAddPropertyListener(
                SYSTEM_OBJECT,
                NonNull::from(&mic_addr),
                Some(device_listener_proc),
                flags_ptr.cast::<c_void>(),
            )
        };
        check_status("AudioObjectAddPropertyListener(DefaultInput)", status)?;
        listener.mic_registered = true;

        let sys_addr = AudioObjectPropertyAddress {
            mSelector: kAudioHardwarePropertyDefaultOutputDevice,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        // SAFETY: Valid address and `flags_ptr` outlives listener registration.
        let status = unsafe {
            AudioObjectAddPropertyListener(
                SYSTEM_OBJECT,
                NonNull::from(&sys_addr),
                Some(device_listener_proc),
                flags_ptr.cast::<c_void>(),
            )
        };
        check_status("AudioObjectAddPropertyListener(DefaultOutput)", status)?;
        listener.sys_registered = true;

        Ok(listener)
    }

    pub fn take_mic_changed(&self) -> bool {
        // SAFETY: `flags_ptr` is non-null while `self` is alive.
        unsafe { (*self.flags_ptr).mic_changed.swap(false, Ordering::AcqRel) }
    }

    pub fn take_sys_changed(&self) -> bool {
        // SAFETY: `flags_ptr` is non-null while `self` is alive.
        unsafe { (*self.flags_ptr).sys_changed.swap(false, Ordering::AcqRel) }
    }
}

impl Drop for DefaultDeviceListener {
    fn drop(&mut self) {
        if self.mic_registered {
            let mic_addr = AudioObjectPropertyAddress {
                mSelector: kAudioHardwarePropertyDefaultInputDevice,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain,
            };
            // SAFETY: Matching the registration performed in `register()`.
            unsafe {
                let _ = AudioObjectRemovePropertyListener(
                    SYSTEM_OBJECT,
                    NonNull::from(&mic_addr),
                    Some(device_listener_proc),
                    self.flags_ptr.cast::<c_void>(),
                );
            }
            self.mic_registered = false;
        }
        if self.sys_registered {
            let sys_addr = AudioObjectPropertyAddress {
                mSelector: kAudioHardwarePropertyDefaultOutputDevice,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMain,
            };
            // SAFETY: Matching the registration performed in `register()`.
            unsafe {
                let _ = AudioObjectRemovePropertyListener(
                    SYSTEM_OBJECT,
                    NonNull::from(&sys_addr),
                    Some(device_listener_proc),
                    self.flags_ptr.cast::<c_void>(),
                );
            }
            self.sys_registered = false;
        }
        if !self.flags_ptr.is_null() {
            let ptr = self.flags_ptr;
            self.flags_ptr = null_mut();
            // SAFETY: Both listeners have been removed before freeing `flags_ptr`.
            unsafe {
                drop(Box::from_raw(ptr));
            }
        }
    }
}
