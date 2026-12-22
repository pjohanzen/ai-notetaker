//! Stereo AAC `.m4a` writer using `ExtAudioFile` (left = `Me`, right = `Others`, ~64 kbps).
//! Finalizes the file on both `finish()` and `Drop` so recordings remain playable.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::{NonNull, null, null_mut};

use objc2_audio_toolbox::{
    AudioConverterRef, AudioConverterSetProperty, AudioFileFlags, ExtAudioFileCreateWithURL,
    ExtAudioFileDispose, ExtAudioFileGetProperty, ExtAudioFileRef, ExtAudioFileSetProperty,
    ExtAudioFileWrite, kAudioConverterEncodeBitRate, kAudioFileM4AType,
    kExtAudioFileProperty_AudioConverter, kExtAudioFileProperty_ClientChannelLayout,
    kExtAudioFileProperty_ClientDataFormat, kExtAudioFileProperty_ConverterConfig,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioChannelBitmap, AudioChannelDescription, AudioChannelLayout,
    AudioStreamBasicDescription, kAudioChannelLayoutTag_Stereo, kAudioFormatFlagsNativeFloatPacked,
    kAudioFormatLinearPCM, kAudioFormatMPEG4AAC,
};
use objc2_core_foundation::CFURL;

use crate::audio::dsp::RECORDING_SAMPLE_RATE_HZ;
use crate::contracts::{AppError, AppResult};

/// Target AAC bitrate for stereo recordings (left `Me`, right `Others`).
pub const RECORDING_BITRATE_BPS: u32 = 64_000;

fn check_status(call: &str, status: i32) -> AppResult<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(AppError::Audio(format!("{call} failed: OSStatus {status}")))
    }
}

fn stereo_channel_layout() -> AudioChannelLayout {
    AudioChannelLayout {
        mChannelLayoutTag: kAudioChannelLayoutTag_Stereo,
        mChannelBitmap: AudioChannelBitmap::empty(),
        mNumberChannelDescriptions: 0,
        mChannelDescriptions: [AudioChannelDescription {
            mChannelLabel: 0,
            mChannelFlags: objc2_core_audio_types::AudioChannelFlags::empty(),
            mCoordinates: [0.0; 3],
        }],
    }
}

pub struct M4aWriter {
    file: ExtAudioFileRef,
    frames_written: u64,
}

// SAFETY: `M4aWriter` owns the `ExtAudioFileRef` exclusively and is only called from the
// single capture worker thread (or moved into `finish`/`drop`).
unsafe impl Send for M4aWriter {}

impl M4aWriter {
    pub fn create(path: &Path) -> AppResult<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|error| {
                AppError::Audio(format!(
                    "Could not create recording directory {}: {error}",
                    parent.display()
                ))
            })?;
        }

        let url = CFURL::from_file_path(path).ok_or_else(|| {
            AppError::Audio(format!("Invalid recording path: {}", path.display()))
        })?;

        let file_asbd = AudioStreamBasicDescription {
            mSampleRate: f64::from(RECORDING_SAMPLE_RATE_HZ),
            mFormatID: kAudioFormatMPEG4AAC,
            mFormatFlags: 0,
            mBytesPerPacket: 0,
            mFramesPerPacket: 0,
            mBytesPerFrame: 0,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 0,
            mReserved: 0,
        };
        let layout = stereo_channel_layout();
        let mut file: ExtAudioFileRef = null_mut();

        // SAFETY: Valid CFURL, ASBD, channel layout, and output handle.
        let status = unsafe {
            ExtAudioFileCreateWithURL(
                &url,
                kAudioFileM4AType,
                NonNull::from(&file_asbd),
                &layout,
                AudioFileFlags::EraseFile.0,
                NonNull::from(&mut file),
            )
        };
        check_status("ExtAudioFileCreateWithURL", status)?;
        if file.is_null() {
            return Err(AppError::Audio(
                "ExtAudioFileCreateWithURL returned a null handle.".into(),
            ));
        }

        let mut writer = Self {
            file,
            frames_written: 0,
        };

        let client_asbd = AudioStreamBasicDescription {
            mSampleRate: f64::from(RECORDING_SAMPLE_RATE_HZ),
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
            mBytesPerPacket: 8,
            mFramesPerPacket: 1,
            mBytesPerFrame: 8,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0,
        };

        // SAFETY: Setting standard client PCM ASBD on valid `self.file`.
        let status = unsafe {
            ExtAudioFileSetProperty(
                writer.file,
                kExtAudioFileProperty_ClientDataFormat,
                size_of::<AudioStreamBasicDescription>() as u32,
                NonNull::from(&client_asbd).cast::<c_void>(),
            )
        };
        check_status("ExtAudioFileSetProperty(ClientDataFormat)", status)?;

        // SAFETY: Explicitly declare discrete stereo layout so left (`Me`) and right (`Others`)
        // are never collapsed or remapped.
        let layout_status = unsafe {
            ExtAudioFileSetProperty(
                writer.file,
                kExtAudioFileProperty_ClientChannelLayout,
                size_of::<AudioChannelLayout>() as u32,
                NonNull::from(&layout).cast::<c_void>(),
            )
        };
        check_status(
            "ExtAudioFileSetProperty(ClientChannelLayout)",
            layout_status,
        )?;

        writer.configure_bitrate(RECORDING_BITRATE_BPS)?;
        Ok(writer)
    }

    fn configure_bitrate(&mut self, bitrate_bps: u32) -> AppResult<()> {
        let mut converter: AudioConverterRef = null_mut();
        let mut size = size_of::<AudioConverterRef>() as u32;
        // SAFETY: Querying the underlying AudioConverter owned by `self.file`.
        let status = unsafe {
            ExtAudioFileGetProperty(
                self.file,
                kExtAudioFileProperty_AudioConverter,
                NonNull::from(&mut size),
                NonNull::from(&mut converter).cast::<c_void>(),
            )
        };
        check_status("ExtAudioFileGetProperty(AudioConverter)", status)?;
        if converter.is_null() {
            return Ok(());
        }

        // SAFETY: Setting `kAudioConverterEncodeBitRate` (u32) on the valid AAC converter.
        let status = unsafe {
            AudioConverterSetProperty(
                converter,
                kAudioConverterEncodeBitRate,
                size_of::<u32>() as u32,
                NonNull::from(&bitrate_bps).cast::<c_void>(),
            )
        };
        check_status("AudioConverterSetProperty(EncodeBitRate)", status)?;

        // Notify ExtAudioFile that its internal converter settings changed.
        let null_config: *const c_void = null();
        // SAFETY: Passing a pointer to NULL tells ExtAudioFile to re-read converter configuration.
        let cfg_status = unsafe {
            ExtAudioFileSetProperty(
                self.file,
                kExtAudioFileProperty_ConverterConfig,
                size_of::<*const c_void>() as u32,
                NonNull::from(&null_config).cast::<c_void>(),
            )
        };
        check_status("ExtAudioFileSetProperty(ConverterConfig)", cfg_status)?;
        Ok(())
    }

    /// Write interleaved stereo `f32` samples (`[L, R, L, R, ...]`).
    pub fn write_interleaved_stereo(&mut self, samples: &[f32]) -> AppResult<()> {
        let frames = samples.len() / 2;
        if frames == 0 || self.file.is_null() {
            return Ok(());
        }
        let byte_len = frames * 2 * size_of::<f32>();
        let abl = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: 2,
                mDataByteSize: u32::try_from(byte_len).unwrap_or(u32::MAX),
                mData: samples.as_ptr().cast_mut().cast::<c_void>(),
            }],
        };
        // SAFETY: `self.file` is valid and `samples` stays alive for the synchronous write.
        let status = unsafe {
            ExtAudioFileWrite(
                self.file,
                u32::try_from(frames).unwrap_or(u32::MAX),
                NonNull::from(&abl),
            )
        };
        check_status("ExtAudioFileWrite", status)?;
        self.frames_written += frames as u64;
        Ok(())
    }

    /// Finalize and close the `.m4a` file, surfacing any `ExtAudioFileDispose` error.
    pub fn finish(mut self) -> AppResult<u64> {
        let frames = self.frames_written;
        if !self.file.is_null() {
            let file = self.file;
            self.file = null_mut();
            // SAFETY: `file` is valid and disposed exactly once.
            let status = unsafe { ExtAudioFileDispose(file) };
            check_status("ExtAudioFileDispose", status)?;
        }
        Ok(frames)
    }
}

impl Drop for M4aWriter {
    fn drop(&mut self) {
        if !self.file.is_null() {
            let file = self.file;
            self.file = null_mut();
            // SAFETY: `file` is valid and has not yet been disposed by `finish()`.
            unsafe {
                let _ = ExtAudioFileDispose(file);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_audio_toolbox::{
        ExtAudioFileOpenURL, ExtAudioFileRead, kExtAudioFileProperty_FileDataFormat,
        kExtAudioFileProperty_FileLengthFrames,
    };
    use tempfile::tempdir;

    #[test]
    fn encodes_stereo_m4a_with_accurate_duration_and_separate_channels() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("stereo-test.m4a");

        let mut writer = M4aWriter::create(&path).unwrap();
        let sample_rate = f64::from(RECORDING_SAMPLE_RATE_HZ);
        let duration_sec = 2.0;
        let total_frames = (sample_rate * duration_sec) as usize;

        // Left (`Me`): 440 Hz tone. Right (`Others`): pure silence.
        let mut interleaved = Vec::with_capacity(total_frames * 2);
        for i in 0..total_frames {
            let t = i as f64 / sample_rate;
            let left = (0.5 * (2.0 * std::f64::consts::PI * 440.0 * t).sin()) as f32;
            interleaved.push(left);
            interleaved.push(0.0);
        }
        for chunk in interleaved.chunks(960 * 2) {
            writer.write_interleaved_stereo(chunk).unwrap();
        }
        let written = writer.finish().unwrap();
        assert_eq!(written, total_frames as u64);

        // Reopen with ExtAudioFile and verify format, duration, and discrete L/R channels.
        let url = CFURL::from_file_path(&path).unwrap();
        let mut reader: ExtAudioFileRef = null_mut();
        let open_status = unsafe { ExtAudioFileOpenURL(&url, NonNull::from(&mut reader)) };
        assert_eq!(open_status, 0, "ExtAudioFileOpenURL failed: {open_status}");

        let mut file_fmt = AudioStreamBasicDescription {
            mSampleRate: 0.0,
            mFormatID: 0,
            mFormatFlags: 0,
            mBytesPerPacket: 0,
            mFramesPerPacket: 0,
            mBytesPerFrame: 0,
            mChannelsPerFrame: 0,
            mBitsPerChannel: 0,
            mReserved: 0,
        };
        let mut size = size_of::<AudioStreamBasicDescription>() as u32;
        let fmt_status = unsafe {
            ExtAudioFileGetProperty(
                reader,
                kExtAudioFileProperty_FileDataFormat,
                NonNull::from(&mut size),
                NonNull::from(&mut file_fmt).cast::<c_void>(),
            )
        };
        assert_eq!(fmt_status, 0);
        assert_eq!(file_fmt.mChannelsPerFrame, 2);
        assert_eq!(file_fmt.mFormatID, kAudioFormatMPEG4AAC);

        let mut length_frames: i64 = 0;
        let mut len_size = size_of::<i64>() as u32;
        let len_status = unsafe {
            ExtAudioFileGetProperty(
                reader,
                kExtAudioFileProperty_FileLengthFrames,
                NonNull::from(&mut len_size),
                NonNull::from(&mut length_frames).cast::<c_void>(),
            )
        };
        assert_eq!(len_status, 0);
        let read_duration_sec = length_frames as f64 / file_fmt.mSampleRate;
        assert!(
            (read_duration_sec - duration_sec).abs() < 0.15,
            "expected ~{duration_sec}s, got {read_duration_sec}s"
        );

        let client_asbd = AudioStreamBasicDescription {
            mSampleRate: sample_rate,
            mFormatID: kAudioFormatLinearPCM,
            mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
            mBytesPerPacket: 8,
            mFramesPerPacket: 1,
            mBytesPerFrame: 8,
            mChannelsPerFrame: 2,
            mBitsPerChannel: 32,
            mReserved: 0,
        };
        let set_status = unsafe {
            ExtAudioFileSetProperty(
                reader,
                kExtAudioFileProperty_ClientDataFormat,
                size_of::<AudioStreamBasicDescription>() as u32,
                NonNull::from(&client_asbd).cast::<c_void>(),
            )
        };
        assert_eq!(set_status, 0);

        let mut decoded = vec![0.0f32; total_frames * 2];
        let mut frames_to_read = total_frames as u32;
        let mut abl = AudioBufferList {
            mNumberBuffers: 1,
            mBuffers: [AudioBuffer {
                mNumberChannels: 2,
                mDataByteSize: (decoded.len() * size_of::<f32>()) as u32,
                mData: decoded.as_mut_ptr().cast::<c_void>(),
            }],
        };
        let read_status = unsafe {
            ExtAudioFileRead(
                reader,
                NonNull::from(&mut frames_to_read),
                NonNull::from(&mut abl),
            )
        };
        assert_eq!(read_status, 0);
        unsafe {
            let _ = ExtAudioFileDispose(reader);
        }

        // Skip encoder priming frames at start and measure RMS of left vs right channels.
        let mut left_sq = 0.0f64;
        let mut right_sq = 0.0f64;
        let start = (total_frames / 4).min(frames_to_read as usize);
        let end = ((total_frames * 3) / 4).min(frames_to_read as usize);
        let count = (end - start).max(1) as f64;
        for frame in start..end {
            let l = f64::from(decoded[frame * 2]);
            let r = f64::from(decoded[frame * 2 + 1]);
            left_sq += l * l;
            right_sq += r * r;
        }
        let left_rms = (left_sq / count).sqrt();
        let right_rms = (right_sq / count).sqrt();
        assert!(left_rms > 0.2, "left channel tone missing: rms={left_rms}");
        assert!(
            right_rms < 0.01,
            "right channel leaked audio from left: rms={right_rms}"
        );
    }
}
