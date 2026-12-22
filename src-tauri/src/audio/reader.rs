//! Reads any part of a stored recording as 16 kHz mono, for the local models.

use std::ffi::c_void;
use std::path::Path;
use std::ptr::{NonNull, null_mut};

use objc2_audio_toolbox::{
    ExtAudioFileDispose, ExtAudioFileGetProperty, ExtAudioFileOpenURL, ExtAudioFileRead,
    ExtAudioFileRef, ExtAudioFileSeek, ExtAudioFileSetProperty,
    kExtAudioFileProperty_ClientDataFormat, kExtAudioFileProperty_FileDataFormat,
    kExtAudioFileProperty_FileLengthFrames,
};
use objc2_core_audio_types::{
    AudioBuffer, AudioBufferList, AudioStreamBasicDescription, kAudioFormatFlagsNativeFloatPacked,
    kAudioFormatLinearPCM,
};
use objc2_core_foundation::CFURL;

use crate::contracts::{AppError, AppResult, STT_SAMPLE_RATE_HZ};

const RATE: i64 = STT_SAMPLE_RATE_HZ as i64;
/// Frames decoded per call into Core Audio.
const BLOCK_FRAMES: usize = 4_096;

/// Which channel to read. A recording holds `Me` on the left and `Others` on the right. An
/// imported file has no such split, so read it with `Mix`. All three are the same for a
/// mono file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Me,
    Others,
    Mix,
}

pub struct RecordingReader {
    file: ExtAudioFileRef,
    channels: usize,
    file_rate: f64,
    duration_ms: i64,
    /// Next 16 kHz frame a read would return without seeking.
    position: i64,
}

// SAFETY: the handle is owned by this value alone and every use needs `&mut self` or `drop`.
unsafe impl Send for RecordingReader {}

fn check(what: &str, status: i32) -> AppResult<()> {
    match status {
        0 => Ok(()),
        _ => Err(AppError::Audio(format!(
            "Could not {what} the recording (OSStatus {status})."
        ))),
    }
}

impl RecordingReader {
    pub fn open(path: &Path) -> AppResult<Self> {
        let url = CFURL::from_file_path(path)
            .ok_or_else(|| AppError::Audio(format!("Invalid path: {}", path.display())))?;
        let mut file: ExtAudioFileRef = null_mut();
        // SAFETY: a valid URL and a valid place for the handle.
        check("open", unsafe {
            ExtAudioFileOpenURL(&url, NonNull::from(&mut file))
        })?;
        // From here on, dropping `reader` closes the file.
        let mut reader = Self {
            file,
            channels: 0,
            file_rate: 0.0,
            duration_ms: 0,
            position: 0,
        };

        let mut format = pcm_format(0);
        // SAFETY: the type is the one this property holds.
        unsafe { reader.get(kExtAudioFileProperty_FileDataFormat, &mut format)? };
        let mut frames = 0_i64;
        // SAFETY: the type is the one this property holds.
        unsafe { reader.get(kExtAudioFileProperty_FileLengthFrames, &mut frames)? };
        if format.mChannelsPerFrame == 0 || format.mSampleRate <= 0.0 {
            return Err(AppError::Audio("The recording has no audio.".into()));
        }
        reader.channels = format.mChannelsPerFrame as usize;
        reader.file_rate = format.mSampleRate;
        reader.duration_ms = (frames as f64 * 1_000.0 / format.mSampleRate) as i64;

        let client = pcm_format(format.mChannelsPerFrame);
        // SAFETY: the property takes this type; the pointer is valid for the call.
        check("read", unsafe {
            ExtAudioFileSetProperty(
                reader.file,
                kExtAudioFileProperty_ClientDataFormat,
                size_of::<AudioStreamBasicDescription>() as u32,
                NonNull::from(&client).cast::<c_void>(),
            )
        })?;
        Ok(reader)
    }

    pub fn duration_ms(&self) -> i64 {
        self.duration_ms
    }

    /// `duration_ms` of audio from `start_ms`. Shorter only where the recording ends. The
    /// whole piece is held in memory, so read long recordings in pieces.
    pub fn read(
        &mut self,
        start_ms: i64,
        duration_ms: i64,
        channel: Channel,
    ) -> AppResult<Vec<f32>> {
        let start = start_ms.max(0) * RATE / 1_000;
        let wanted = usize::try_from(duration_ms.max(0) * RATE / 1_000).unwrap_or(0);
        if start != self.position {
            // Offsets are in the file's own sample rate, not ours.
            let offset = (start as f64 * self.file_rate / RATE as f64).round() as i64;
            // SAFETY: the handle is open.
            check("seek in", unsafe { ExtAudioFileSeek(self.file, offset) })?;
            self.position = start;
        }

        let mut out = Vec::with_capacity(wanted);
        let mut block = vec![0.0_f32; BLOCK_FRAMES * self.channels];
        while out.len() < wanted {
            let mut frames = (wanted - out.len()).min(BLOCK_FRAMES) as u32;
            let mut list = AudioBufferList {
                mNumberBuffers: 1,
                mBuffers: [AudioBuffer {
                    mNumberChannels: self.channels as u32,
                    mDataByteSize: frames * (self.channels * size_of::<f32>()) as u32,
                    mData: block.as_mut_ptr().cast::<c_void>(),
                }],
            };
            // SAFETY: `block` holds at least `frames` interleaved frames and outlives the call.
            check("read", unsafe {
                ExtAudioFileRead(
                    self.file,
                    NonNull::from(&mut frames),
                    NonNull::from(&mut list),
                )
            })?;
            if frames == 0 {
                break;
            }
            let decoded = &block[..frames as usize * self.channels];
            out.extend(
                decoded
                    .chunks_exact(self.channels)
                    .map(|frame| match channel {
                        Channel::Me => frame[0],
                        Channel::Others => frame[1.min(frame.len() - 1)],
                        Channel::Mix => frame.iter().sum::<f32>() / frame.len() as f32,
                    }),
            );
            self.position += i64::from(frames);
        }
        Ok(out)
    }

    /// # Safety
    /// `T` must be the type Core Audio defines for `property`.
    unsafe fn get<T>(&self, property: u32, value: &mut T) -> AppResult<()> {
        let mut size = size_of::<T>() as u32;
        // SAFETY: `value` is valid for `size` bytes; the caller vouches for the type.
        check("read", unsafe {
            ExtAudioFileGetProperty(
                self.file,
                property,
                NonNull::from(&mut size),
                NonNull::from(value).cast::<c_void>(),
            )
        })
    }
}

impl Drop for RecordingReader {
    fn drop(&mut self) {
        // SAFETY: opened in `open` and closed only here.
        unsafe {
            let _ = ExtAudioFileDispose(self.file);
        }
    }
}

/// Interleaved 32-bit float at 16 kHz.
fn pcm_format(channels: u32) -> AudioStreamBasicDescription {
    let frame_bytes = channels * size_of::<f32>() as u32;
    AudioStreamBasicDescription {
        mSampleRate: f64::from(STT_SAMPLE_RATE_HZ),
        mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked,
        mBytesPerPacket: frame_bytes,
        mFramesPerPacket: 1,
        mBytesPerFrame: frame_bytes,
        mChannelsPerFrame: channels,
        mBitsPerChannel: 32,
        mReserved: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::{dsp::RECORDING_SAMPLE_RATE_HZ, writer::M4aWriter};

    /// Loudness of `samples` at one frequency.
    fn tone(samples: &[f32], hz: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, sample) in samples.iter().enumerate() {
            let phase = 2.0 * std::f64::consts::PI * hz * i as f64 / RATE as f64;
            re += f64::from(*sample) * phase.cos();
            im += f64::from(*sample) * phase.sin();
        }
        2.0 * (re * re + im * im).sqrt() / samples.len() as f64
    }

    #[test]
    fn reads_the_right_channel_at_the_right_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("recording.m4a");
        let rate = f64::from(RECORDING_SAMPLE_RATE_HZ);
        // Me hums at 300 Hz throughout. Others are silent, then hum at 900 Hz from 2 s on.
        let mut samples = Vec::new();
        for i in 0..(rate * 4.0) as usize {
            let t = i as f64 / rate;
            let hum = |hz: f64| (0.4 * (2.0 * std::f64::consts::PI * hz * t).sin()) as f32;
            samples.push(hum(300.0));
            samples.push(if t < 2.0 { 0.0 } else { hum(900.0) });
        }
        let mut writer = M4aWriter::create(&path).unwrap();
        writer.write_interleaved_stereo(&samples).unwrap();
        writer.finish().unwrap();

        let mut reader = RecordingReader::open(&path).unwrap();
        assert!((reader.duration_ms() - 4_000).abs() < 100);

        let late = reader.read(2_500, 1_000, Channel::Others).unwrap();
        assert_eq!(late.len(), 16_000);
        assert!(tone(&late, 900.0) > 0.3 && tone(&late, 300.0) < 0.02);
        // Going backwards works, and the silent part is silent.
        let early = reader.read(500, 1_000, Channel::Others).unwrap();
        assert!(tone(&early, 900.0) < 0.02);
        let me = reader.read(500, 1_000, Channel::Me).unwrap();
        assert!(tone(&me, 300.0) > 0.3);
        let mix = reader.read(2_500, 1_000, Channel::Mix).unwrap();
        assert!(tone(&mix, 300.0) > 0.15 && tone(&mix, 900.0) > 0.15);

        // The sound starts where it should after a seek, to within a few milliseconds.
        let edge = reader.read(1_900, 200, Channel::Others).unwrap();
        let onset = edge.iter().position(|sample| sample.abs() > 0.1).unwrap();
        assert!((onset as i64 - 1_600).abs() < 160, "onset at {onset}");

        // Reading in consecutive pieces gives the same samples as reading at once.
        let whole = reader.read(2_000, 1_000, Channel::Me).unwrap();
        let mut pieces = reader.read(2_000, 500, Channel::Me).unwrap();
        pieces.extend(reader.read(2_500, 500, Channel::Me).unwrap());
        assert_eq!(pieces.len(), whole.len());
        assert!(pieces.iter().zip(&whole).all(|(a, b)| (a - b).abs() < 1e-3));

        // Past the end there is nothing, and it is not an error.
        assert!(reader.read(60_000, 500, Channel::Mix).unwrap().is_empty());
        assert!(reader.read(3_800, 1_000, Channel::Mix).unwrap().len() < 8_000);
    }

    #[test]
    fn a_missing_file_is_an_error() {
        assert!(RecordingReader::open(Path::new("/nonexistent/a.m4a")).is_err());
    }
}
