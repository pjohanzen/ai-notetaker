//! Persistent `AudioConverter` wrapper for sample-rate conversion and PCM format conversion.

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};

use objc2_audio_toolbox::{
    AudioConverterDispose, AudioConverterFillComplexBuffer, AudioConverterNew, AudioConverterRef,
    AudioConverterReset, AudioConverterSetProperty, kAudioConverterQuality_High,
    kAudioConverterSampleRateConverterQuality,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, AudioStreamPacketDescription,
    kAudioFormatFlagIsPacked, kAudioFormatFlagIsSignedInteger, kAudioFormatFlagsNativeFloatPacked,
    kAudioFormatLinearPCM,
};

use crate::contracts::{AppError, AppResult};

/// Sentinel OSStatus returned by our input callback when no more input frames remain
/// for the current call. `AudioConverterFillComplexBuffer` returns this code along
/// with any output frames produced so far, without discarding converter filter state.
const NO_DATA_STATUS: i32 = 0x6e6f_6474; // 'nodt'

fn check_status(call: &str, status: i32) -> AppResult<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(AppError::Audio(format!("{call} failed: OSStatus {status}")))
    }
}

pub fn mono_f32_asbd(sample_rate: f64) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: sample_rate,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
        mBytesPerPacket: 4,
        mFramesPerPacket: 1,
        mBytesPerFrame: 4,
        mChannelsPerFrame: 1,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

pub fn mono_i16_asbd(sample_rate: f64) -> AudioStreamBasicDescription {
    AudioStreamBasicDescription {
        mSampleRate: sample_rate,
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsSignedInteger | kAudioFormatFlagIsPacked,
        mBytesPerPacket: 2,
        mFramesPerPacket: 1,
        mBytesPerFrame: 2,
        mChannelsPerFrame: 1,
        mBitsPerChannel: 16,
        mReserved: 0,
    }
}

struct InputFeed<'a> {
    data: &'a [f32],
    offset: usize,
}

unsafe extern "C-unwind" fn input_f32_proc(
    _converter: AudioConverterRef,
    io_number_data_packets: NonNull<u32>,
    io_data: NonNull<AudioBufferList>,
    _out_data_packet_description: *mut *mut AudioStreamPacketDescription,
    in_user_data: *mut c_void,
) -> i32 {
    // SAFETY: Caller passes a valid mutable reference to `InputFeed` for the synchronous
    // duration of `AudioConverterFillComplexBuffer`.
    let feed = unsafe { &mut *(in_user_data.cast::<InputFeed<'_>>()) };
    let packets_out = io_number_data_packets.as_ptr();
    let abl = io_data.as_ptr();

    if feed.offset >= feed.data.len() {
        unsafe {
            *packets_out = 0;
            (*abl).mBuffers[0].mNumberChannels = 1;
            (*abl).mBuffers[0].mDataByteSize = 0;
            (*abl).mBuffers[0].mData = null_mut();
        }
        return NO_DATA_STATUS;
    }

    let remaining = &feed.data[feed.offset..];
    let byte_len = std::mem::size_of_val(remaining);
    // SAFETY: AudioConverter only reads from the input buffer; advancing `offset` guarantees
    // each sample is supplied once and stays alive until `AudioConverterFillComplexBuffer` returns.
    unsafe {
        (*abl).mBuffers[0].mNumberChannels = 1;
        (*abl).mBuffers[0].mDataByteSize = u32::try_from(byte_len).unwrap_or(u32::MAX);
        (*abl).mBuffers[0].mData = remaining.as_ptr().cast_mut().cast::<c_void>();
        *packets_out = u32::try_from(remaining.len()).unwrap_or(u32::MAX);
    }
    feed.offset = feed.data.len();
    0
}

/// Persistent Core Audio converter keeping sample-rate conversion filter state across calls.
pub struct PcmConverter {
    converter: AudioConverterRef,
    src_rate: f64,
    dst_rate: f64,
    dst_is_i16: bool,
    scratch_f32: Vec<f32>,
    scratch_i16: Vec<i16>,
}

// SAFETY: `PcmConverter` owns the `AudioConverterRef` exclusively and only accesses it through
// `&mut self` on the single capture worker thread.
unsafe impl Send for PcmConverter {}

impl PcmConverter {
    pub fn new_f32(src_rate: f64, dst_rate: f64) -> AppResult<Self> {
        Self::create(
            mono_f32_asbd(src_rate),
            mono_f32_asbd(dst_rate),
            src_rate,
            dst_rate,
            false,
        )
    }

    pub fn new_i16(src_rate: f64, dst_rate: f64) -> AppResult<Self> {
        Self::create(
            mono_f32_asbd(src_rate),
            mono_i16_asbd(dst_rate),
            src_rate,
            dst_rate,
            true,
        )
    }

    fn create(
        src: AudioStreamBasicDescription,
        dst: AudioStreamBasicDescription,
        src_rate: f64,
        dst_rate: f64,
        dst_is_i16: bool,
    ) -> AppResult<Self> {
        let mut converter: AudioConverterRef = null_mut();
        // SAFETY: Valid pointers to stack ASBDs and output `AudioConverterRef`.
        let status = unsafe {
            AudioConverterNew(
                NonNull::from(&src),
                NonNull::from(&dst),
                NonNull::from(&mut converter),
            )
        };
        check_status("AudioConverterNew", status)?;
        if converter.is_null() {
            return Err(AppError::Audio(
                "AudioConverterNew returned a null converter.".into(),
            ));
        }

        let quality = kAudioConverterQuality_High;
        // SAFETY: Setting standard u32 SRC quality property on valid `converter`.
        let quality_ptr = NonNull::from(&quality).cast::<c_void>();
        let q_status = unsafe {
            AudioConverterSetProperty(
                converter,
                kAudioConverterSampleRateConverterQuality,
                size_of::<u32>() as u32,
                quality_ptr,
            )
        };
        if q_status != 0 {
            // Best effort: some no-SRC converters reject SRC quality; keep going if valid.
        }

        Ok(Self {
            converter,
            src_rate,
            dst_rate,
            dst_is_i16,
            scratch_f32: vec![0.0; 4_096],
            scratch_i16: vec![0; 4_096],
        })
    }

    pub fn reset(&mut self) {
        // SAFETY: `self.converter` is valid and owned exclusively by `self`.
        let _ = unsafe { AudioConverterReset(self.converter) };
    }

    /// Convert mono `f32` input samples to mono `f32` output samples, appending to `out`.
    pub fn convert_f32(&mut self, input: &[f32], out: &mut Vec<f32>) -> AppResult<()> {
        debug_assert!(!self.dst_is_i16);
        out.clear();
        if input.is_empty() {
            return Ok(());
        }
        let ratio = self.dst_rate / self.src_rate;
        let est_frames = ((input.len() as f64) * ratio).ceil() as usize + 64;
        if self.scratch_f32.len() < est_frames {
            self.scratch_f32.resize(est_frames, 0.0);
        }

        let mut feed = InputFeed {
            data: input,
            offset: 0,
        };

        loop {
            let capacity = self.scratch_f32.len();
            let mut packets = u32::try_from(capacity).unwrap_or(u32::MAX);
            let mut abl = AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer {
                    mNumberChannels: 1,
                    mDataByteSize: u32::try_from(capacity * size_of::<f32>()).unwrap_or(u32::MAX),
                    mData: self.scratch_f32.as_mut_ptr().cast::<c_void>(),
                }],
            };

            // SAFETY: All pointers are valid for the duration of this synchronous call.
            let status = unsafe {
                AudioConverterFillComplexBuffer(
                    self.converter,
                    Some(input_f32_proc),
                    (&mut feed as *mut InputFeed<'_>).cast::<c_void>(),
                    NonNull::from(&mut packets),
                    NonNull::from(&mut abl),
                    null_mut(),
                )
            };
            if status != 0 && status != NO_DATA_STATUS {
                return check_status("AudioConverterFillComplexBuffer", status);
            }
            let produced = packets as usize;
            if produced > 0 {
                out.extend_from_slice(&self.scratch_f32[..produced.min(capacity)]);
            }
            if status == NO_DATA_STATUS || produced == 0 {
                break;
            }
        }
        Ok(())
    }

    /// Convert mono `f32` input samples to mono `i16` output samples, appending to `out`.
    pub fn convert_i16(&mut self, input: &[f32], out: &mut Vec<i16>) -> AppResult<()> {
        debug_assert!(self.dst_is_i16);
        out.clear();
        if input.is_empty() {
            return Ok(());
        }
        let ratio = self.dst_rate / self.src_rate;
        let est_frames = ((input.len() as f64) * ratio).ceil() as usize + 64;
        if self.scratch_i16.len() < est_frames {
            self.scratch_i16.resize(est_frames, 0);
        }

        let mut feed = InputFeed {
            data: input,
            offset: 0,
        };

        loop {
            let capacity = self.scratch_i16.len();
            let mut packets = u32::try_from(capacity).unwrap_or(u32::MAX);
            let mut abl = AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer {
                    mNumberChannels: 1,
                    mDataByteSize: u32::try_from(capacity * size_of::<i16>()).unwrap_or(u32::MAX),
                    mData: self.scratch_i16.as_mut_ptr().cast::<c_void>(),
                }],
            };

            // SAFETY: All pointers are valid for the duration of this synchronous call.
            let status = unsafe {
                AudioConverterFillComplexBuffer(
                    self.converter,
                    Some(input_f32_proc),
                    (&mut feed as *mut InputFeed<'_>).cast::<c_void>(),
                    NonNull::from(&mut packets),
                    NonNull::from(&mut abl),
                    null_mut(),
                )
            };
            if status != 0 && status != NO_DATA_STATUS {
                return check_status("AudioConverterFillComplexBuffer", status);
            }
            let produced = packets as usize;
            if produced > 0 {
                out.extend_from_slice(&self.scratch_i16[..produced.min(capacity)]);
            }
            if status == NO_DATA_STATUS || produced == 0 {
                break;
            }
        }
        Ok(())
    }
}

impl Drop for PcmConverter {
    fn drop(&mut self) {
        if !self.converter.is_null() {
            // SAFETY: `self.converter` is valid and disposed once on drop.
            unsafe {
                let _ = AudioConverterDispose(self.converter);
            }
            self.converter = null_mut();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_44100_to_48000_f32_and_48000_to_16000_i16_persistently() {
        let mut to_48k = PcmConverter::new_f32(44_100.0, 48_000.0).unwrap();
        let mut to_16k = PcmConverter::new_i16(48_000.0, 16_000.0).unwrap();
        let mut buf_48k = Vec::new();
        let mut buf_16k = Vec::new();

        let mut total_48k = 0usize;
        let mut total_16k = 0usize;
        let mut phase = 0.0f64;
        let chunk_len = 882usize; // 20 ms at 44.1 kHz
        for _ in 0..50 {
            let input: Vec<f32> = (0..chunk_len)
                .map(|_| {
                    let s = (0.5 * phase.sin()) as f32;
                    phase += 2.0 * std::f64::consts::PI * 440.0 / 44_100.0;
                    s
                })
                .collect();
            to_48k.convert_f32(&input, &mut buf_48k).unwrap();
            total_48k += buf_48k.len();
            to_16k.convert_i16(&buf_48k, &mut buf_16k).unwrap();
            total_16k += buf_16k.len();
        }

        // 1 second of audio: expect ~48,000 f32 frames and ~16,000 i16 frames.
        assert!(
            (47_000..=48_500).contains(&total_48k),
            "unexpected 48k frame count: {total_48k}"
        );
        assert!(
            (15_500..=16_200).contains(&total_16k),
            "unexpected 16k frame count: {total_16k}"
        );
    }
}
