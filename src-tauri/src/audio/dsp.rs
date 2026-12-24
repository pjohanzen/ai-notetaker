//! Pure, safe audio processing helpers: ring buffer plumbing, format normalization,
//! meeting-clock alignment with drift correction, level metering, silence gating,
//! exact-zero detection, and dropped-frame throttling.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use ringbuf::HeapRb;
use ringbuf::traits::{Consumer, Observer, Producer, Raw, Split};
use ringbuf::wrap::CachingCons;
use ringbuf::wrap::CachingProd;

use crate::contracts::{
    AppResult, AudioFrame, CaptureWarning, CaptureWarningKind, LEVEL_EVENT_INTERVAL_MS, LevelEvent,
    STT_SAMPLE_RATE_HZ, Track,
};

/// Canonical sample rate for the stereo AAC `.m4a` recording.
pub const RECORDING_SAMPLE_RATE_HZ: u32 = 48_000;

/// 100 ms STT frame size at 16 kHz.
pub const STT_FRAME_SAMPLES: usize = (STT_SAMPLE_RATE_HZ as usize) / 10;

/// Silence gate pre-roll: 3 frames = 300 ms.
pub const GATE_PRE_ROLL_FRAMES: usize = 3;

/// Silence gate hangover: 8 frames = 800 ms.
pub const GATE_HANGOVER_FRAMES: usize = 8;

/// Maximum time between `FramesDropped` warnings per track.
pub const DROP_WARNING_INTERVAL_MS: i64 = 10_000;

/// Exact-zero duration before `NoSignal` fires on the microphone.
pub const MIC_NO_SIGNAL_MS: i64 = 3_000;

/// Exact-zero duration before `NoSignal` fires on system audio while output runs.
pub const SYSTEM_NO_SIGNAL_MS: i64 = 10_000;

/// Gap threshold above which the timeline aligner inserts silence (or trims overlap)
/// immediately rather than slewing drift.
const GAP_THRESHOLD_FRAMES: i64 = (RECORDING_SAMPLE_RATE_HZ as i64) / 10; // 100 ms

/// Deadband inside which small jitter is ignored by drift correction.
const DRIFT_DEADBAND_FRAMES: f64 = (RECORDING_SAMPLE_RATE_HZ as f64) * 0.002; // 2 ms

/// Maximum frames inserted or dropped per `align_chunk` call for smooth drift correction.
const MAX_SLEW_FRAMES_PER_CALL: usize = 16;

/// How far behind real time a quiet track may lag before the worker pads it with silence.
pub const TRACK_FLUSH_LAG_MS: i64 = 200;

/// Upper bound on each track's queued recording samples (~2 s at 48 kHz) so memory stays constant.
pub const MAX_RECORDING_QUEUE_FRAMES: usize = (RECORDING_SAMPLE_RATE_HZ as usize) * 2;

/// Metadata for one IOProc packet pushed alongside its interleaved `f32` samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketMeta {
    pub host_time_ns: u64,
    pub frames: u32,
}

/// Supported Core Audio Linear PCM layouts normalized into interleaved `f32`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RawPcmFormat {
    pub sample_rate: f64,
    pub channels: u32,
    pub bits_per_channel: u32,
    pub bytes_per_frame: u32,
    pub is_float: bool,
    pub is_signed_int: bool,
    pub is_big_endian: bool,
    pub is_non_interleaved: bool,
}

impl RawPcmFormat {
    pub fn bytes_per_sample(&self) -> usize {
        (self.bits_per_channel / 8) as usize
    }

    pub fn is_supported(&self) -> bool {
        if self.sample_rate <= 0.0 || self.channels == 0 {
            return false;
        }
        matches!(
            (self.is_float, self.is_signed_int, self.bits_per_channel),
            (true, _, 32) | (false, true, 16) | (false, true, 32)
        )
    }
}

/// Read one normalized `f32` sample from `bytes` at `offset`.
#[inline]
fn decode_sample(bytes: &[u8], offset: usize, fmt: &RawPcmFormat) -> f32 {
    if fmt.is_float && fmt.bits_per_channel == 32 {
        let end = offset + 4;
        if end > bytes.len() {
            return 0.0;
        }
        let raw = [
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ];
        if fmt.is_big_endian {
            f32::from_be_bytes(raw)
        } else {
            f32::from_le_bytes(raw)
        }
    } else if fmt.is_signed_int && fmt.bits_per_channel == 16 {
        let end = offset + 2;
        if end > bytes.len() {
            return 0.0;
        }
        let raw = [bytes[offset], bytes[offset + 1]];
        let sample = if fmt.is_big_endian {
            i16::from_be_bytes(raw)
        } else {
            i16::from_le_bytes(raw)
        };
        f32::from(sample) / 32_768.0
    } else if fmt.is_signed_int && fmt.bits_per_channel == 32 {
        let end = offset + 4;
        if end > bytes.len() {
            return 0.0;
        }
        let raw = [
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ];
        let sample = if fmt.is_big_endian {
            i32::from_be_bytes(raw)
        } else {
            i32::from_le_bytes(raw)
        };
        (sample as f64 / 2_147_483_648.0) as f32
    } else {
        0.0
    }
}

/// A borrowed view of one buffer from an `AudioBufferList`.
#[derive(Clone, Copy)]
pub struct AudioBufferView<'a> {
    pub channels: u32,
    pub data: &'a [u8],
}

/// Compute the number of sample frames present in `buffers` for `fmt`.
pub fn buffer_frame_count(buffers: &[AudioBufferView<'_>], fmt: &RawPcmFormat) -> usize {
    if buffers.is_empty() || !fmt.is_supported() {
        return 0;
    }
    let bps = fmt.bytes_per_sample();
    if bps == 0 {
        return 0;
    }
    if fmt.is_non_interleaved {
        let mut min_frames = usize::MAX;
        for buf in buffers {
            let stride = (buf.channels.max(1) as usize) * bps;
            if stride == 0 {
                return 0;
            }
            min_frames = min_frames.min(buf.data.len() / stride);
        }
        if min_frames == usize::MAX {
            0
        } else {
            min_frames
        }
    } else {
        let frame_bytes = if fmt.bytes_per_frame > 0 {
            fmt.bytes_per_frame as usize
        } else {
            (fmt.channels as usize) * bps
        };
        buffers[0].data.len().checked_div(frame_bytes).unwrap_or(0)
    }
}

/// Call `emit` once for every sample in interleaved order (`frame 0 ch 0, frame 0 ch 1, ...`).
/// Allocation-free so it is safe to call from a real-time IOProc.
pub fn for_each_interleaved_f32(
    buffers: &[AudioBufferView<'_>],
    fmt: &RawPcmFormat,
    frames: usize,
    mut emit: impl FnMut(f32),
) {
    let bps = fmt.bytes_per_sample();
    let channels = fmt.channels as usize;
    if fmt.is_non_interleaved {
        for frame in 0..frames {
            let mut emitted_ch = 0usize;
            for buf in buffers {
                let buf_ch = buf.channels.max(1) as usize;
                let frame_stride = buf_ch * bps;
                for c in 0..buf_ch {
                    if emitted_ch >= channels {
                        break;
                    }
                    let offset = frame * frame_stride + c * bps;
                    emit(decode_sample(buf.data, offset, fmt));
                    emitted_ch += 1;
                }
            }
            while emitted_ch < channels {
                emit(0.0);
                emitted_ch += 1;
            }
        }
    } else {
        let buf = buffers[0];
        let frame_bytes = if fmt.bytes_per_frame > 0 {
            fmt.bytes_per_frame as usize
        } else {
            channels * bps
        };
        for frame in 0..frames {
            let base = frame * frame_bytes;
            for ch in 0..channels {
                emit(decode_sample(buf.data, base + ch * bps, fmt));
            }
        }
    }
}

/// Normalize arbitrary mono/stereo/multichannel interleaved/planar PCM buffers into a `Vec<f32>`.
#[cfg(test)]
pub fn normalize_to_interleaved_f32(
    buffers: &[AudioBufferView<'_>],
    fmt: &RawPcmFormat,
) -> Vec<f32> {
    let frames = buffer_frame_count(buffers, fmt);
    let mut out = Vec::with_capacity(frames * fmt.channels as usize);
    for_each_interleaved_f32(buffers, fmt, frames, |s| out.push(s));
    out
}

/// Downmix interleaved `channels`-channel `f32` samples into mono `f32` samples.
pub fn downmix_to_mono_f32(interleaved: &[f32], channels: u32, out: &mut Vec<f32>) {
    out.clear();
    let ch = channels.max(1) as usize;
    if ch == 1 {
        out.extend_from_slice(interleaved);
        return;
    }
    let frames = interleaved.len() / ch;
    out.reserve(frames);
    let inv = 1.0 / (ch as f32);
    for frame in interleaved.chunks_exact(ch) {
        let mut sum = 0.0f32;
        for &s in frame {
            sum += s;
        }
        out.push(sum * inv);
    }
}

/// Interleave left (`me`) and right (`others`) mono `f32` slices into stereo `[L, R, L, R, ...]`.
pub fn interleave_stereo(left: &[f32], right: &[f32], out: &mut Vec<f32>) {
    debug_assert_eq!(left.len(), right.len());
    let n = left.len().min(right.len());
    out.clear();
    out.reserve(n * 2);
    for i in 0..n {
        out.push(left[i]);
        out.push(right[i]);
    }
}

/// Lock-free SPSC producer side held by the Core Audio IOProc.
pub struct RingProducer {
    samples: CachingProd<Arc<HeapRb<f32>>>,
    meta: CachingProd<Arc<HeapRb<PacketMeta>>>,
    dropped_frames: Arc<AtomicU64>,
    channels: usize,
}

impl RingProducer {
    /// Push normalized samples from an `AudioBufferList` into the bounded ring buffers.
    /// Zero allocations, zero locks, zero Objective-C messages. Drops the entire packet
    /// and increments `dropped_frames` if either buffer lacks space.
    #[inline]
    pub fn push_buffers(
        &mut self,
        buffers: &[AudioBufferView<'_>],
        fmt: &RawPcmFormat,
        host_time_ns: u64,
    ) {
        let frames = buffer_frame_count(buffers, fmt);
        if frames == 0 {
            return;
        }
        let needed_samples = match frames.checked_mul(self.channels) {
            Some(n) => n,
            None => {
                self.dropped_frames
                    .fetch_add(frames as u64, Ordering::Relaxed);
                return;
            }
        };
        if self.samples.vacant_len() < needed_samples || self.meta.vacant_len() < 1 {
            self.dropped_frames
                .fetch_add(frames as u64, Ordering::Relaxed);
            return;
        }

        // Write directly into the ring buffer's vacant memory slices.
        let (first, second) = self.samples.vacant_slices_mut();
        let first_len = first.len();
        let mut idx = 0usize;
        for_each_interleaved_f32(buffers, fmt, frames, |s| {
            if idx < first_len {
                first[idx].write(s);
            } else {
                second[idx - first_len].write(s);
            }
            idx += 1;
        });
        // SAFETY: We checked `vacant_len() >= needed_samples` and wrote exactly `idx` elements
        // (equal to `needed_samples`) sequentially into `first` then `second`.
        unsafe {
            self.samples.advance_write_index(idx);
        }
        let _ = self.meta.try_push(PacketMeta {
            host_time_ns,
            frames: u32::try_from(frames).unwrap_or(u32::MAX),
        });
    }

    #[cfg(test)]
    pub fn push_interleaved_f32(&mut self, data: &[f32], host_time_ns: u64) -> bool {
        let frames = data.len() / self.channels.max(1);
        if frames == 0 {
            return true;
        }
        if self.samples.vacant_len() < data.len() || self.meta.vacant_len() < 1 {
            self.dropped_frames
                .fetch_add(frames as u64, Ordering::Relaxed);
            return false;
        }
        let written = self.samples.push_slice(data);
        debug_assert_eq!(written, data.len());
        let _ = self.meta.try_push(PacketMeta {
            host_time_ns,
            frames: u32::try_from(frames).unwrap_or(u32::MAX),
        });
        true
    }
}

/// Lock-free SPSC consumer side held by the single capture worker thread.
pub struct RingConsumer {
    samples: CachingCons<Arc<HeapRb<f32>>>,
    meta: CachingCons<Arc<HeapRb<PacketMeta>>>,
    dropped_frames: Arc<AtomicU64>,
    channels: usize,
}

impl RingConsumer {
    /// Pop the next packet and append its interleaved `f32` samples to `out`.
    pub fn pop_packet(&mut self, out: &mut Vec<f32>) -> Option<PacketMeta> {
        let meta = self.meta.try_pop()?;
        let count = (meta.frames as usize) * self.channels;
        out.clear();
        out.resize(count, 0.0);
        let read = self.samples.pop_slice(out);
        out.truncate(read);
        Some(meta)
    }

    /// Take and reset the cumulative count of overflowed frames since the last call.
    pub fn take_dropped(&self) -> u64 {
        self.dropped_frames.swap(0, Ordering::Relaxed)
    }

    pub fn channels(&self) -> u32 {
        self.channels as u32
    }
}

/// Create a bounded SPSC ring pair sized for ~1 second of audio at `sample_rate` and `channels`.
pub fn create_track_ring(
    sample_rate: f64,
    channels: u32,
    buffer_seconds: f64,
) -> (RingProducer, RingConsumer) {
    let ch = channels.max(1) as usize;
    let frames_cap = ((sample_rate * buffer_seconds).ceil() as usize).max(4_096);
    let samples_cap = frames_cap * ch;
    let meta_cap = (frames_cap / 64).max(256);

    let (sample_prod, sample_cons) = HeapRb::<f32>::new(samples_cap).split();
    let (meta_prod, meta_cons) = HeapRb::<PacketMeta>::new(meta_cap).split();
    let dropped_frames = Arc::new(AtomicU64::new(0));

    (
        RingProducer {
            samples: sample_prod,
            meta: meta_prod,
            dropped_frames: Arc::clone(&dropped_frames),
            channels: ch,
        },
        RingConsumer {
            samples: sample_cons,
            meta: meta_cons,
            dropped_frames,
            channels: ch,
        },
    )
}

/// Aligns one track's incoming packets (tagged with host-time nanoseconds) onto the shared
/// meeting timeline at `sample_rate`. Fills gaps with silence and smoothly compensates for
/// clock drift so cumulative timeline error stays well under 50 ms even after two hours.
pub struct TimelineAligner {
    t0_ns: u64,
    sample_rate: f64,
    cursor_frames: i64,
    smoothed_drift: f64,
}

/// Result of aligning one packet to the meeting timeline.
pub struct AlignedPacket {
    /// Leading silence frames inserted for a gap (must also advance STT time).
    pub gap_silence_frames: usize,
    /// Aligned samples appended to `out` (after `gap_silence_frames` of zeros).
    pub total_emitted_frames: usize,
}

impl TimelineAligner {
    pub fn new(t0_ns: u64, sample_rate: u32) -> Self {
        Self {
            t0_ns,
            sample_rate: sample_rate as f64,
            cursor_frames: 0,
            smoothed_drift: 0.0,
        }
    }

    pub fn cursor_frames(&self) -> i64 {
        self.cursor_frames
    }

    pub fn frame_for_host_time(&self, host_time_ns: u64) -> i64 {
        let delta_ns = host_time_ns as i128 - self.t0_ns as i128;
        ((delta_ns as f64) * self.sample_rate / 1_000_000_000.0).round() as i64
    }

    /// Place `samples` starting at `host_time_ns` onto the timeline, writing any required
    /// leading silence and drift-compensated samples into `out` (cleared first).
    pub fn align_packet(
        &mut self,
        host_time_ns: u64,
        samples: &[f32],
        out: &mut Vec<f32>,
    ) -> AlignedPacket {
        out.clear();
        if samples.is_empty() {
            return AlignedPacket {
                gap_silence_frames: 0,
                total_emitted_frames: 0,
            };
        }

        let raw_target = self.frame_for_host_time(host_time_ns);
        // Trim any audio that arrived before t0.
        let (target, slice) = if raw_target < 0 {
            let skip = (-raw_target) as usize;
            if skip >= samples.len() {
                return AlignedPacket {
                    gap_silence_frames: 0,
                    total_emitted_frames: 0,
                };
            }
            (0i64, &samples[skip..])
        } else {
            (raw_target, samples)
        };

        let drift = target - self.cursor_frames;
        let mut gap_silence_frames = 0usize;

        if drift > GAP_THRESHOLD_FRAMES {
            // Genuine gap (late start, dropout, or device switch): fill with exact silence.
            let pad = drift as usize;
            out.resize(pad, 0.0);
            out.extend_from_slice(slice);
            self.cursor_frames += (pad + slice.len()) as i64;
            self.smoothed_drift = 0.0;
            gap_silence_frames = pad;
        } else if drift < -GAP_THRESHOLD_FRAMES {
            // Large rewind (rare timestamp jump): drop overlapping leading samples.
            let trim = (-drift) as usize;
            if trim < slice.len() {
                let kept = &slice[trim..];
                out.extend_from_slice(kept);
                self.cursor_frames += kept.len() as i64;
            }
            self.smoothed_drift = 0.0;
        } else {
            // Steady-state clock tracking: smooth EMA filters out callback jitter while
            // pulling persistent drift back inside the deadband.
            self.smoothed_drift = self.smoothed_drift * 0.9 + (drift as f64) * 0.1;
            if self.smoothed_drift > DRIFT_DEADBAND_FRAMES {
                let insert = ((self.smoothed_drift - DRIFT_DEADBAND_FRAMES * 0.5).ceil() as usize)
                    .min(MAX_SLEW_FRAMES_PER_CALL)
                    .min(slice.len());
                emit_with_inserted(slice, insert, out);
                self.cursor_frames += out.len() as i64;
                self.smoothed_drift -= insert as f64;
            } else if self.smoothed_drift < -DRIFT_DEADBAND_FRAMES {
                let drop = ((-self.smoothed_drift - DRIFT_DEADBAND_FRAMES * 0.5).ceil() as usize)
                    .min(MAX_SLEW_FRAMES_PER_CALL)
                    .min(slice.len().saturating_sub(1));
                emit_with_dropped(slice, drop, out);
                self.cursor_frames += out.len() as i64;
                self.smoothed_drift += drop as f64;
            } else {
                out.extend_from_slice(slice);
                self.cursor_frames += slice.len() as i64;
            }
        }

        AlignedPacket {
            gap_silence_frames,
            total_emitted_frames: out.len(),
        }
    }

    /// Pad silence up to `target_frame` if the track is behind by at least `min_lag_frames`.
    /// Returns the number of silent frames generated.
    pub fn pad_silence_to(&mut self, target_frame: i64, min_lag_frames: i64) -> usize {
        if target_frame - self.cursor_frames < min_lag_frames {
            return 0;
        }
        let pad = (target_frame - self.cursor_frames).max(0) as usize;
        self.cursor_frames += pad as i64;
        self.smoothed_drift = 0.0;
        pad
    }
}

/// Spread `insert` duplicated samples evenly across `slice` to gently lengthen a slow stream.
fn emit_with_inserted(slice: &[f32], insert: usize, out: &mut Vec<f32>) {
    if insert == 0 || slice.is_empty() {
        out.extend_from_slice(slice);
        return;
    }
    let n = slice.len();
    out.reserve(n + insert);
    let mut inserted = 0usize;
    for (i, &s) in slice.iter().enumerate() {
        out.push(s);
        let due = ((i + 1) * insert) / n;
        if due > inserted {
            out.push(s);
            inserted += 1;
        }
    }
}

/// Skip `drop` samples evenly across `slice` to gently shorten a fast stream.
fn emit_with_dropped(slice: &[f32], drop: usize, out: &mut Vec<f32>) {
    if drop == 0 || slice.is_empty() {
        out.extend_from_slice(slice);
        return;
    }
    let n = slice.len();
    out.reserve(n.saturating_sub(drop));
    let mut dropped = 0usize;
    for (i, &s) in slice.iter().enumerate() {
        let due = ((i + 1) * drop) / n;
        if due > dropped {
            dropped += 1;
            continue;
        }
        out.push(s);
    }
}

/// Tracks linear peak levels (0.0..=1.0) for both tracks and emits at `LEVEL_EVENT_INTERVAL_MS`.
pub struct LevelMeter {
    mic_peak: f32,
    system_peak: f32,
    last_emit_ms: i64,
}

impl LevelMeter {
    pub fn new(start_ms: i64) -> Self {
        Self {
            mic_peak: 0.0,
            system_peak: 0.0,
            last_emit_ms: start_ms,
        }
    }

    pub fn observe(&mut self, track: Track, samples: &[f32]) {
        let mut peak = match track {
            Track::Me => self.mic_peak,
            Track::Others => self.system_peak,
        };
        for &s in samples {
            let a = s.abs().clamp(0.0, 1.0);
            if a > peak {
                peak = a;
            }
        }
        match track {
            Track::Me => self.mic_peak = peak,
            Track::Others => self.system_peak = peak,
        }
    }

    pub fn poll(&mut self, elapsed_ms: i64) -> Option<LevelEvent> {
        if elapsed_ms - self.last_emit_ms < LEVEL_EVENT_INTERVAL_MS as i64 {
            return None;
        }
        let event = LevelEvent {
            mic_peak: self.mic_peak,
            system_peak: self.system_peak,
            elapsed_ms,
        };
        self.mic_peak = 0.0;
        self.system_peak = 0.0;
        self.last_emit_ms = elapsed_ms;
        Some(event)
    }
}

/// Per-track silence gate over 100 ms `16 kHz i16` frames.
/// Uses an adaptive noise floor, ~300 ms pre-roll, and ~800 ms hangover.
/// Digital silence (all exact zeros) is always gated.
pub struct SilenceGate {
    pending: Vec<i16>,
    /// Meeting sample index (at `STT_SAMPLE_RATE_HZ`) of `pending[0]`.
    cursor_samples: i64,
    pre_roll: VecDeque<AudioFrame>,
    hangover_remaining: usize,
    noise_floor: f32,
}

impl SilenceGate {
    const INITIAL_NOISE_FLOOR: f32 = 0.001;
    const MIN_NOISE_FLOOR: f32 = 0.0005;
    const MAX_NOISE_FLOOR: f32 = 0.03;
    const MIN_THRESHOLD: f32 = 0.004;
    const THRESHOLD_RATIO: f32 = 3.5;

    pub fn new() -> Self {
        Self {
            pending: Vec::with_capacity(STT_FRAME_SAMPLES * 2),
            cursor_samples: 0,
            pre_roll: VecDeque::with_capacity(GATE_PRE_ROLL_FRAMES),
            hangover_remaining: 0,
            noise_floor: Self::INITIAL_NOISE_FLOOR,
        }
    }

    /// Skip a silence gap on the meeting timeline without emitting frames.
    pub fn advance_silence(&mut self, samples_16k: usize) {
        if samples_16k == 0 {
            return;
        }
        // Discard partial buffered frame if it would now be discontinuous across the gap.
        let discarded = self.pending.len() as i64;
        self.pending.clear();
        self.pre_roll.clear();
        self.hangover_remaining = 0;
        self.cursor_samples += discarded + samples_16k as i64;
    }

    /// Push converted 16 kHz mono `i16` samples and emit any frames that pass the gate.
    pub fn push(&mut self, samples: &[i16], out: &mut Vec<AudioFrame>) {
        self.pending.extend_from_slice(samples);
        while self.pending.len() >= STT_FRAME_SAMPLES {
            let chunk: Vec<i16> = self.pending.drain(..STT_FRAME_SAMPLES).collect();
            let start_ms = (self.cursor_samples * 1000) / i64::from(STT_SAMPLE_RATE_HZ);
            self.cursor_samples += STT_FRAME_SAMPLES as i64;
            self.process_frame(
                AudioFrame {
                    start_ms,
                    samples: chunk,
                },
                out,
            );
        }
    }

    fn process_frame(&mut self, frame: AudioFrame, out: &mut Vec<AudioFrame>) {
        let all_zero = frame.samples.iter().all(|&s| s == 0);
        if all_zero {
            // Digital silence is always gated and never enters pre-roll or refreshes hangover.
            if self.hangover_remaining > 0 {
                self.hangover_remaining -= 1;
            }
            return;
        }

        let rms = frame_rms(&frame.samples);
        let threshold = (self.noise_floor * Self::THRESHOLD_RATIO).max(Self::MIN_THRESHOLD);
        let above_threshold = rms >= threshold;

        if above_threshold {
            // Flush buffered pre-roll frames in order before the triggering speech frame.
            while let Some(pre) = self.pre_roll.pop_front() {
                out.push(pre);
            }
            self.hangover_remaining = GATE_HANGOVER_FRAMES;
            out.push(frame);
        } else if self.hangover_remaining > 0 {
            self.hangover_remaining -= 1;
            out.push(frame);
        } else {
            // Update noise floor only from non-silent, inactive frames (or steady ambient levels).
            if rms < self.noise_floor {
                self.noise_floor = (self.noise_floor * 0.85 + rms * 0.15)
                    .clamp(Self::MIN_NOISE_FLOOR, Self::MAX_NOISE_FLOOR);
            } else {
                self.noise_floor = (self.noise_floor * 0.98 + rms * 0.02)
                    .clamp(Self::MIN_NOISE_FLOOR, Self::MAX_NOISE_FLOOR);
            }

            if self.pre_roll.len() == GATE_PRE_ROLL_FRAMES {
                self.pre_roll.pop_front();
            }
            self.pre_roll.push_back(frame);
        }
    }
}

impl Default for SilenceGate {
    fn default() -> Self {
        Self::new()
    }
}

fn frame_rms(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sum_sq = 0.0f64;
    for &s in samples {
        let v = f64::from(s) / 32_768.0;
        sum_sq += v * v;
    }
    (sum_sq / samples.len() as f64).sqrt() as f32
}

/// Detects prolonged exact digital silence per track and raises `NoSignal` once per episode.
pub struct NoSignalDetector {
    track: Track,
    threshold_frames: u64,
    zero_frames: u64,
    warned: bool,
}

impl NoSignalDetector {
    pub fn new(track: Track, sample_rate: u32) -> Self {
        let ms = match track {
            Track::Me => MIC_NO_SIGNAL_MS,
            Track::Others => SYSTEM_NO_SIGNAL_MS,
        };
        let threshold_frames = ((i64::from(sample_rate) * ms) / 1000).max(1) as u64;
        Self {
            track,
            threshold_frames,
            zero_frames: 0,
            warned: false,
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let ms = match self.track {
            Track::Me => MIC_NO_SIGNAL_MS,
            Track::Others => SYSTEM_NO_SIGNAL_MS,
        };
        self.threshold_frames = ((i64::from(sample_rate) * ms) / 1000).max(1) as u64;
    }

    /// Observe raw mono `f32` samples. For `Track::Others`, pass `active = false` when the
    /// output device is not running so idle silence never triggers a false warning.
    pub fn observe(&mut self, samples: &[f32], active: bool) -> Option<CaptureWarning> {
        if samples.is_empty() {
            return None;
        }
        if !active {
            self.zero_frames = 0;
            self.warned = false;
            return None;
        }
        let all_exact_zero = samples.iter().all(|&s| s == 0.0);
        if !all_exact_zero {
            self.zero_frames = 0;
            self.warned = false;
            return None;
        }

        self.zero_frames = self.zero_frames.saturating_add(samples.len() as u64);
        if !self.warned && self.zero_frames >= self.threshold_frames {
            self.warned = true;
            let message = match self.track {
                Track::Me => {
                    "Microphone is sending only silence. Check that it is not muted or blocked."
                }
                Track::Others => {
                    "System audio is sending only silence while audio is playing. Check Screen & System Audio Recording permission."
                }
            };
            return Some(CaptureWarning {
                track: self.track,
                kind: CaptureWarningKind::NoSignal,
                message: message.into(),
            });
        }
        None
    }
}

/// Aggregates dropped frame counts and emits at most one `FramesDropped` warning per 10 s.
pub struct DropAccumulator {
    track: Track,
    pending_frames: u64,
    last_warn_ms: Option<i64>,
}

impl DropAccumulator {
    pub fn new(track: Track) -> Self {
        Self {
            track,
            pending_frames: 0,
            last_warn_ms: None,
        }
    }

    pub fn add(&mut self, frames: u64) {
        self.pending_frames = self.pending_frames.saturating_add(frames);
    }

    pub fn poll(&mut self, elapsed_ms: i64) -> Option<CaptureWarning> {
        if self.pending_frames == 0 {
            return None;
        }
        if let Some(last) = self.last_warn_ms
            && elapsed_ms - last < DROP_WARNING_INTERVAL_MS
        {
            return None;
        }
        let dropped = self.pending_frames;
        self.pending_frames = 0;
        self.last_warn_ms = Some(elapsed_ms);
        let label = match self.track {
            Track::Me => "microphone",
            Track::Others => "system audio",
        };
        Some(CaptureWarning {
            track: self.track,
            kind: CaptureWarningKind::FramesDropped,
            message: format!("Dropped {dropped} {label} audio frames in the last 10 seconds."),
        })
    }
}

// ------------------------------------------------------------ speaker bleed
//
// On a call without headphones the microphone hears the speakers, and the others' words would be
// transcribed as `Me`. `BleedGate` lowers the microphone for speech recognition only where it is
// no more than that echo. Each 10 ms block is compared with what the process tap played shortly
// before it, on the shared meeting timeline.

/// 10 ms at 16 kHz.
pub const BLEED_BLOCK_SAMPLES: usize = (STT_SAMPLE_RATE_HZ as usize) / 100;
const BLEED_BLOCK_MS: u32 = 10;
/// The level of `Others` is kept for the last 5.12 s.
const BLEED_REF_BLOCKS: usize = 512;
/// The echo's delay is estimated over the last 640 ms.
const BLEED_ENV_BLOCKS: usize = 64;
const BLEED_ENV_MIN: usize = 30;
/// Blocks in a row that must point at the same delay before it is believed.
const BLEED_LAG_VOTES: u32 = 5;
/// Blocks the coupling is first taken from.
const BLEED_WARMUP_BLOCKS: u32 = 8;
const BLEED_MIN_COUPLING: f32 = 0.01;
/// A larger step of the microphone's position than this is a jump, not converter jitter.
const BLEED_JUMP_SAMPLES: i64 = 2 * BLEED_BLOCK_SAMPLES as i64;
const BLEED_MIN_CAPACITY: usize = (STT_SAMPLE_RATE_HZ as usize) / 5;

/// Every level is an RMS as a share of full scale.
#[derive(Debug, Clone, Copy)]
pub struct BleedGateConfig {
    /// The echo reaches the microphone this long after the process tap has the audio, at least.
    /// Default 10 ms.
    pub min_lag_ms: u32,
    /// And at most. Default 120 ms.
    pub max_lag_ms: u32,
    /// A room goes on ringing: reflections are allowed for this long past the longest delay.
    /// Default 60 ms.
    pub tail_ms: u32,
    /// How long a block waits for `Others` before it counts as silent. Default 60 ms.
    pub max_wait_ms: u32,
    /// Held back while the gate is closed, so that opening reaches the start of a syllable.
    /// Default 50 ms.
    pub lookback_ms: u32,
    /// After the user spoke, only this much echo alone closes the gate. Default 200 ms.
    pub hold_ms: u32,
    /// The user is heard when the microphone is this far above the predicted echo. Default 1.7,
    /// about 4.6 dB.
    pub margin: f32,
    /// And above this share of the loudest echo of the whole lag window and its tail, so that a
    /// room's ringing after `Others` stops is not taken for speech. Default 0.35.
    pub tail_share: f32,
    /// Gain on a block that is only echo. Default 0.01, -40 dB.
    pub closed_gain: f32,
    /// Default 5 ms.
    pub open_ramp_ms: u32,
    /// Default 20 ms.
    pub close_ramp_ms: u32,
    /// `Others` below this cannot be heard as an echo. Default 0.002, -54 dBFS.
    pub others_floor: f32,
    /// The microphone below this is not speech. Default 0.003, -50 dBFS.
    pub mic_floor: f32,
    /// The user talking while `Others` is silent, which keeps the gate open for `hold_ms`.
    /// Default 0.012, -38 dBFS.
    pub speech_level: f32,
    /// How closely the microphone's level must follow `Others` to learn from it. Default 0.7.
    pub min_correlation: f32,
    /// Ceiling of the learnt coupling. Above 1 because the tap hears audio before the volume
    /// control. Default 8.
    pub max_coupling: f32,
    /// Share of the way the coupling moves towards a lower observation. Default 0.15.
    pub fall: f32,
    /// And towards a higher one. Default 0.03.
    pub rise: f32,
}

impl Default for BleedGateConfig {
    fn default() -> Self {
        Self {
            min_lag_ms: 10,
            max_lag_ms: 120,
            tail_ms: 60,
            max_wait_ms: 60,
            lookback_ms: 50,
            hold_ms: 200,
            margin: 1.7,
            tail_share: 0.35,
            closed_gain: 0.01,
            open_ramp_ms: 5,
            close_ramp_ms: 20,
            others_floor: 0.002,
            mic_floor: 0.003,
            speech_level: 0.012,
            min_correlation: 0.7,
            max_coupling: 8.0,
            fall: 0.15,
            rise: 0.03,
        }
    }
}

/// The level of `Others` over one block of the meeting timeline.
#[derive(Debug, Clone, Copy)]
struct RefBlock {
    block: i64,
    sum_sq: f64,
    count: u32,
}

/// Pure: positions are sample indices at 16 kHz on the meeting timeline, and the microphone's own
/// samples are the only clock. Nothing is allocated after `new`, apart from what the caller's `out`
/// grows to. Every microphone sample comes out exactly once, in order.
pub struct BleedGate {
    config: BleedGateConfig,
    enabled: Arc<AtomicBool>,
    min_lag: i64,
    max_lag: i64,
    /// The longest delay plus the room's tail.
    max_reach: i64,
    wait_samples: i64,
    lookback_blocks: usize,
    hold_blocks: u32,
    open_step: f32,
    close_step: f32,

    /// Microphone samples not released yet.
    mic: VecDeque<i16>,
    /// Position after the last sample of `mic`.
    mic_end: i64,
    /// Decided blocks at the front of `mic`: whether each passes.
    decided: VecDeque<bool>,
    last_open: bool,
    gain: f32,

    reference: Vec<RefBlock>,
    /// `Others` is known, as sound or as silence, up to here.
    others_end: i64,
    /// `Others` did not come in time: blocks no longer wait until it sends again.
    others_absent: bool,

    /// Microphone levels by block, for estimating the delay.
    env: [(i64, f32); BLEED_ENV_BLOCKS],
    env_len: usize,
    env_next: usize,
    lag: Option<i64>,
    lag_candidate: i64,
    lag_votes: u32,
    coupling: Option<f32>,
    warmup_log: f32,
    warmup_blocks: u32,
    /// Blocks the gate stays open because the user was speaking.
    hold: u32,
}

impl BleedGate {
    pub fn new(config: BleedGateConfig, enabled: Arc<AtomicBool>) -> Self {
        let blocks = |ms: u32| (ms / BLEED_BLOCK_MS) as usize;
        let samples = |ms: u32| blocks(ms) * BLEED_BLOCK_SAMPLES;
        let step = |ms: u32| (1.0 - config.closed_gain) / samples(ms).max(1) as f32;
        let min_lag = blocks(config.min_lag_ms).max(1) as i64;
        let max_lag =
            (blocks(config.max_lag_ms) as i64).clamp(min_lag, BLEED_REF_BLOCKS as i64 / 2);
        let lookback_blocks = blocks(config.lookback_ms);
        let capacity = ((lookback_blocks + blocks(config.max_wait_ms) + 3) * BLEED_BLOCK_SAMPLES)
            .max(BLEED_MIN_CAPACITY);
        Self {
            config,
            enabled,
            min_lag,
            max_lag,
            max_reach: max_lag + blocks(config.tail_ms) as i64,
            wait_samples: samples(config.max_wait_ms) as i64,
            lookback_blocks,
            hold_blocks: blocks(config.hold_ms) as u32,
            open_step: step(config.open_ramp_ms),
            close_step: step(config.close_ramp_ms),
            mic: VecDeque::with_capacity(capacity),
            mic_end: 0,
            decided: VecDeque::with_capacity(capacity / BLEED_BLOCK_SAMPLES + 1),
            last_open: true,
            gain: 1.0,
            reference: vec![
                RefBlock {
                    block: i64::MIN,
                    sum_sq: 0.0,
                    count: 0,
                };
                BLEED_REF_BLOCKS
            ],
            others_end: 0,
            others_absent: false,
            env: [(0, 0.0); BLEED_ENV_BLOCKS],
            env_len: 0,
            env_next: 0,
            lag: None,
            lag_candidate: 0,
            lag_votes: 0,
            coupling: None,
            warmup_log: 0.0,
            warmup_blocks: 0,
            hold: 0,
        }
    }

    /// What the process tap played from `position` on.
    pub fn push_others(&mut self, position: i64, samples: &[i16]) {
        if samples.is_empty() {
            return;
        }
        for (at, &sample) in (position..).zip(samples) {
            let block = at.div_euclid(BLEED_BLOCK_SAMPLES as i64);
            let slot = &mut self.reference[block.rem_euclid(BLEED_REF_BLOCKS as i64) as usize];
            if slot.block != block {
                *slot = RefBlock {
                    block,
                    sum_sq: 0.0,
                    count: 0,
                };
            }
            let value = f64::from(sample) / 32_768.0;
            slot.sum_sq += value * value;
            slot.count += 1;
        }
        self.others_end = self.others_end.max(position + samples.len() as i64);
        self.others_absent = false;
    }

    /// `Others` played nothing up to `position`.
    pub fn others_silent_until(&mut self, position: i64) {
        self.others_end = self.others_end.max(position);
    }

    /// Takes the microphone's samples from `position` on, and appends to `out` those that are
    /// decided. Switched off, they pass at once and unchanged.
    pub fn push_mic(&mut self, position: i64, samples: &[i16], out: &mut Vec<i16>) {
        if !self.mic.is_empty() && (position - self.mic_end).abs() > BLEED_JUMP_SAMPLES {
            self.flush(out);
        }
        self.mic_end = position;
        for piece in samples.chunks(BLEED_BLOCK_SAMPLES) {
            self.mic_end += piece.len() as i64;
            if self.enabled.load(Ordering::Relaxed) {
                self.mic.extend(piece);
                self.decide_ready(out);
            } else {
                self.pass_all(out);
                out.extend_from_slice(piece);
            }
        }
    }

    /// Releases every waiting sample, without waiting for `Others`. Before the timeline jumps,
    /// before a device is rebuilt, and at the end.
    pub fn flush(&mut self, out: &mut Vec<i16>) {
        if !self.enabled.load(Ordering::Relaxed) {
            self.pass_all(out);
            return;
        }
        while let Some(position) = self.next_undecided() {
            self.decide(position);
        }
        self.release(out, true);
        // Less than a block is left: it goes the way of the block before it.
        let rest = self.mic.len();
        self.emit(rest, self.last_open, out);
    }

    /// Forgets how the speakers reach the microphone, after either device changed.
    pub fn reset_echo_path(&mut self) {
        self.env_len = 0;
        self.env_next = 0;
        self.lag = None;
        self.lag_votes = 0;
        self.coupling = None;
        self.warmup_log = 0.0;
        self.warmup_blocks = 0;
        self.hold = 0;
    }

    fn pass_all(&mut self, out: &mut Vec<i16>) {
        out.extend(self.mic.drain(..));
        self.decided.clear();
        self.gain = 1.0;
        self.last_open = true;
        self.hold = 0;
    }

    /// Position of the first full block not decided yet.
    fn next_undecided(&self) -> Option<i64> {
        let start = self.decided.len() * BLEED_BLOCK_SAMPLES;
        let waiting = self.mic.len().checked_sub(start)?;
        (waiting >= BLEED_BLOCK_SAMPLES).then(|| self.mic_end - waiting as i64)
    }

    fn decide_ready(&mut self, out: &mut Vec<i16>) {
        while let Some(position) = self.next_undecided() {
            // The shortest echo of this block left the tap `min_lag` before it.
            let needed = position - (self.min_lag - 1) * BLEED_BLOCK_SAMPLES as i64;
            if !self.others_absent && self.others_end < needed {
                if self.mic_end - (position + BLEED_BLOCK_SAMPLES as i64) < self.wait_samples {
                    break;
                }
                self.others_absent = true;
            }
            self.decide(position);
            self.release(out, false);
        }
    }

    /// Decides the block at the front of the undecided samples.
    fn decide(&mut self, position: i64) {
        let start = self.decided.len() * BLEED_BLOCK_SAMPLES;
        let sum_sq: f64 = self
            .mic
            .range(start..start + BLEED_BLOCK_SAMPLES)
            .map(|&sample| {
                let value = f64::from(sample) / 32_768.0;
                value * value
            })
            .sum();
        let level = (sum_sq / BLEED_BLOCK_SAMPLES as f64).sqrt() as f32;
        // The nearest block, so that a few samples of converter jitter cannot move it.
        let block =
            (position + BLEED_BLOCK_SAMPLES as i64 / 2).div_euclid(BLEED_BLOCK_SAMPLES as i64);
        let open = self.judge(block, level);
        self.decided.push_back(open);
        self.last_open = open;
    }

    fn judge(&mut self, block: i64, level: f32) -> bool {
        self.env[self.env_next] = (block, level);
        self.env_next = (self.env_next + 1) % BLEED_ENV_BLOCKS;
        self.env_len = (self.env_len + 1).min(BLEED_ENV_BLOCKS);
        self.hold = self.hold.saturating_sub(1);

        let loudest = self.loudest(block, self.min_lag, self.max_reach);
        if loudest < self.config.others_floor {
            if level > self.config.speech_level {
                self.hold = self.hold_blocks;
            }
            return true;
        }
        self.learn(block, level);
        // Nothing learnt, such as with headphones: keep what the microphone has.
        let Some(coupling) = self.coupling else {
            return true;
        };
        // Once the delay is known, only the audio around it can be in this block at full level;
        // later reflections are weaker and covered by `tail_share`. A wider window would keep the
        // gate shut for a word that starts just after `Others` stops.
        let near = match self.lag {
            Some(lag) => self.loudest(
                block,
                (lag - 2).max(self.min_lag),
                (lag + 2).min(self.max_reach),
            ),
            None => loudest,
        };
        let echo = (near * self.config.margin).max(loudest * self.config.tail_share);
        if level > (coupling * echo).max(self.config.mic_floor) {
            self.hold = self.hold_blocks;
            // The look-back: what led up to this is the user too.
            self.decided.iter_mut().for_each(|open| *open = true);
            return true;
        }
        self.hold > 0
    }

    /// Finds the echo's delay, and how loud the echo is for what `Others` plays.
    fn learn(&mut self, block: i64, level: f32) {
        let mut follows = false;
        if self.env_len >= BLEED_ENV_MIN {
            let (mut best, mut best_lag) = (0.0_f32, self.min_lag);
            for lag in self.min_lag..=self.max_lag {
                let correlation = self.correlation(lag);
                if correlation > best {
                    (best, best_lag) = (correlation, lag);
                }
            }
            if best >= self.config.min_correlation {
                if (best_lag - self.lag_candidate).abs() <= 1 {
                    self.lag_votes = self.lag_votes.saturating_add(1);
                } else {
                    self.lag_votes = 1;
                }
                self.lag_candidate = best_lag;
                if self.lag_votes >= BLEED_LAG_VOTES {
                    self.lag = Some(best_lag);
                    follows = true;
                }
            } else {
                self.lag_votes = 0;
            }
        }
        let Some(lag) = self.lag else {
            return;
        };
        // Only where `Others` holds its level for a moment: at an edge, a delay that falls
        // between two blocks would skew the ratio.
        let at = block - lag;
        let here = self.reference_level(at);
        let (before, after) = (self.reference_level(at - 1), self.reference_level(at + 1));
        if here < self.config.others_floor
            || before.min(after) < 0.6 * here
            || before.max(after) > 1.6 * here
        {
            return;
        }
        let observed = level / here;
        let audible = level > self.config.mic_floor;
        let ceiling = self.config.max_coupling;
        match self.coupling {
            None if follows && audible => {
                self.warmup_log += observed.ln();
                self.warmup_blocks += 1;
                if self.warmup_blocks >= BLEED_WARMUP_BLOCKS {
                    let mean = (self.warmup_log / self.warmup_blocks as f32).exp();
                    self.coupling = Some(mean.clamp(BLEED_MIN_COUPLING, ceiling));
                }
            }
            // The microphone holds at least the echo, so a quieter block bounds the coupling
            // whether or not it follows: with headphones this takes it to nothing.
            Some(coupling) if observed < coupling => {
                let next = coupling + (observed - coupling) * self.config.fall;
                self.coupling = Some(next.max(BLEED_MIN_COUPLING));
            }
            Some(coupling) if follows && audible => {
                let towards = observed.min(2.0 * coupling);
                let next = coupling + (towards - coupling) * self.config.rise;
                self.coupling = Some(next.min(ceiling));
            }
            _ => {}
        }
    }

    /// Pearson correlation of the microphone's level with `Others` `lag` blocks earlier.
    fn correlation(&self, lag: i64) -> f32 {
        let (mut x, mut y, mut xx, mut yy, mut xy) = (0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32);
        for &(block, level) in &self.env[..self.env_len] {
            let other = self.reference_level(block - lag);
            x += level;
            y += other;
            xx += level * level;
            yy += other * other;
            xy += level * other;
        }
        let n = self.env_len as f32;
        let (var_x, var_y) = (xx - x * x / n, yy - y * y / n);
        // A level that does not move says nothing about what it follows.
        if var_x <= 1e-7 || var_y <= 1e-7 {
            return 0.0;
        }
        (xy - x * y / n) / (var_x * var_y).sqrt()
    }

    fn reference_level(&self, block: i64) -> f32 {
        let slot = &self.reference[block.rem_euclid(BLEED_REF_BLOCKS as i64) as usize];
        if slot.block != block || slot.count == 0 {
            return 0.0;
        }
        (slot.sum_sq / f64::from(slot.count)).sqrt() as f32
    }

    /// The loudest `Others` block between `from` and `to` blocks before `block`.
    fn loudest(&self, block: i64, from: i64, to: i64) -> f32 {
        (from..=to)
            .map(|lag| self.reference_level(block - lag))
            .fold(0.0, f32::max)
    }

    fn release(&mut self, out: &mut Vec<i16>, all: bool) {
        while let Some(&open) = self.decided.front() {
            // While closed, the newest blocks wait: an opening may still reach them.
            if !all && !open && self.decided.len() <= self.lookback_blocks {
                break;
            }
            self.decided.pop_front();
            self.emit(BLEED_BLOCK_SAMPLES, open, out);
        }
    }

    /// Moves `count` samples out, the gain ramping towards open or closed.
    fn emit(&mut self, count: usize, open: bool, out: &mut Vec<i16>) {
        let target = if open { 1.0 } else { self.config.closed_gain };
        for sample in self.mic.drain(..count.min(self.mic.len())) {
            self.gain = if self.gain < target {
                (self.gain + self.open_step).min(target)
            } else {
                (self.gain - self.close_step).max(target)
            };
            out.push(if self.gain >= 1.0 {
                sample
            } else {
                (f32::from(sample) * self.gain).round() as i16
            });
        }
    }
}

/// Samples read from each channel at a time.
const GATED_STEP_SAMPLES: usize = (STT_SAMPLE_RATE_HZ as usize) / 10;

/// The gate over a finished stereo recording: the microphone channel as speech recognition should
/// hear it. `read` gives both channels from a sample on, `Me` first. Both are read in step and only
/// what was asked for is held, so memory does not grow with the recording.
pub struct GatedRecording<R> {
    gate: BleedGate,
    read: R,
    /// Gated samples from `start` on.
    ready: VecDeque<i16>,
    start: usize,
    next_read: usize,
    ended: bool,
    scratch: Vec<i16>,
}

impl<R> GatedRecording<R>
where
    R: FnMut(usize, usize) -> AppResult<(Vec<i16>, Vec<i16>)>,
{
    pub fn new(read: R) -> Self {
        Self {
            gate: BleedGate::new(BleedGateConfig::default(), Arc::new(AtomicBool::new(true))),
            read,
            ready: VecDeque::new(),
            start: 0,
            next_read: 0,
            ended: false,
            scratch: Vec::with_capacity(GATED_STEP_SAMPLES * 2),
        }
    }

    /// Up to `count` samples from `from`, fewer only where the recording ends. `from` never goes
    /// back before an earlier call's.
    pub fn samples(&mut self, from: usize, count: usize) -> AppResult<Vec<i16>> {
        let wanted = from.saturating_add(count);
        loop {
            let skip = from.saturating_sub(self.start).min(self.ready.len());
            self.ready.drain(..skip);
            self.start += skip;
            if self.ended || self.start + self.ready.len() >= wanted {
                break;
            }
            let (me, others) = (self.read)(self.next_read, GATED_STEP_SAMPLES)?;
            self.scratch.clear();
            if me.is_empty() {
                self.ended = true;
                self.gate.flush(&mut self.scratch);
            } else {
                let position = self.next_read as i64;
                self.gate.push_others(position, &others);
                self.gate.push_mic(position, &me, &mut self.scratch);
                self.next_read += me.len();
            }
            self.ready.extend(self.scratch.drain(..));
        }
        Ok(self.ready.iter().take(count).copied().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_buffer_stays_bounded_and_counts_overflow() {
        let (mut prod, mut cons) = create_track_ring(100.0, 1, 1.0);
        let chunk = vec![0.25f32; 1024];
        let mut rejected = 0usize;
        for i in 0..20 {
            if !prod.push_interleaved_f32(&chunk, i * 10_000_000) {
                rejected += 1;
            }
        }
        assert!(rejected > 0, "bounded ring buffer must reject overflow");
        let dropped = cons.take_dropped();
        assert_eq!(dropped, (rejected * chunk.len()) as u64);
        assert_eq!(cons.take_dropped(), 0, "take_dropped must reset counter");

        let mut out = Vec::new();
        let mut popped = 0usize;
        while cons.pop_packet(&mut out).is_some() {
            popped += out.len();
        }
        assert!(popped <= 4096);
    }

    #[test]
    fn meter_cadence_and_peak_reset() {
        let mut meter = LevelMeter::new(0);
        meter.observe(Track::Me, &[0.0, -0.75, 0.25]);
        meter.observe(Track::Others, &[0.4, 0.1]);

        assert!(meter.poll(40).is_none());
        let first = meter.poll(LEVEL_EVENT_INTERVAL_MS as i64).unwrap();
        assert!((first.mic_peak - 0.75).abs() < 1e-6);
        assert!((first.system_peak - 0.4).abs() < 1e-6);
        assert_eq!(first.elapsed_ms, LEVEL_EVENT_INTERVAL_MS as i64);

        // Next interval with no samples must report reset peaks of 0.0.
        assert!(meter.poll(120).is_none());
        let second = meter.poll((LEVEL_EVENT_INTERVAL_MS * 2) as i64).unwrap();
        assert_eq!(second.mic_peak, 0.0);
        assert_eq!(second.system_peak, 0.0);
    }

    #[test]
    fn gate_opens_holds_closes_includes_preroll_and_ignores_digital_silence() {
        let mut gate = SilenceGate::new();
        let mut out = Vec::new();

        let ambient = vec![20i16; STT_FRAME_SAMPLES]; // rms ~ 0.0006, non-zero
        let speech = vec![8_000i16; STT_FRAME_SAMPLES]; // rms ~ 0.24
        let zeros = vec![0i16; STT_FRAME_SAMPLES];

        // 5 ambient frames: stay closed, keep last 3 as pre-roll (200, 300, 400 ms).
        for _ in 0..5 {
            gate.push(&ambient, &mut out);
        }
        assert!(out.is_empty());

        // Speech at 500 ms opens the gate and flushes 300 ms pre-roll + speech.
        gate.push(&speech, &mut out);
        let starts: Vec<i64> = out.iter().map(|f| f.start_ms).collect();
        assert_eq!(starts, vec![200, 300, 400, 500]);

        // Hangover holds for 8 frames (600..=1300 ms), then closes at 1400 ms.
        out.clear();
        for _ in 0..10 {
            gate.push(&ambient, &mut out);
        }
        let hangover_starts: Vec<i64> = out.iter().map(|f| f.start_ms).collect();
        assert_eq!(hangover_starts.len(), GATE_HANGOVER_FRAMES);
        assert_eq!(hangover_starts.first(), Some(&600));
        assert_eq!(hangover_starts.last(), Some(&1300));

        // Digital silence is always gated, even right after speech opens hangover.
        out.clear();
        gate.push(&speech, &mut out);
        assert!(!out.is_empty());
        out.clear();
        for _ in 0..3 {
            gate.push(&zeros, &mut out);
        }
        assert!(out.is_empty(), "digital silence must never be emitted");
    }

    #[test]
    fn start_ms_is_exact_after_gated_gap() {
        let mut gate = SilenceGate::new();
        let mut out = Vec::new();
        let speech = vec![8_000i16; STT_FRAME_SAMPLES];
        let zeros = vec![0i16; STT_FRAME_SAMPLES];

        gate.push(&speech, &mut out);
        assert_eq!(out[0].start_ms, 0);

        out.clear();
        // 50 frames = 5 seconds of digital silence.
        for _ in 0..50 {
            gate.push(&zeros, &mut out);
        }
        assert!(out.is_empty());

        // Jump an additional 10 seconds across an explicit timeline gap.
        gate.advance_silence(STT_SAMPLE_RATE_HZ as usize * 10);

        gate.push(&speech, &mut out);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].start_ms, 15_100);
    }

    #[test]
    fn gap_filling_and_drift_correction_over_two_simulated_hours() {
        let sample_rate = RECORDING_SAMPLE_RATE_HZ;
        let mut aligner = TimelineAligner::new(0, sample_rate);
        let chunk_frames = 960usize; // 20 ms
        let samples = vec![0.1f32; chunk_frames];
        let mut out = Vec::new();

        // Simulate a device running +120 ppm fast over 2 hours (7200 s).
        // Without drift correction: 7200 * 120e-6 = 864 ms drift (far above 50 ms).
        let total_chunks = (7_200 * 1_000) / 20;
        let chunk_ns_device = 20_000_000.0 * (1.0 - 0.000_120);
        let mut host_ns = 0.0f64;

        // Inject a 500 ms gap at 10 minutes.
        let gap_at = (600 * 1_000) / 20;
        let mut gap_inserted = 0usize;

        for i in 0..total_chunks {
            if i == gap_at {
                host_ns += 500_000_000.0;
            }
            let aligned = aligner.align_packet(host_ns as u64, &samples, &mut out);
            gap_inserted += aligned.gap_silence_frames;
            host_ns += chunk_ns_device;
        }

        let expected_end_frame = aligner.frame_for_host_time(host_ns as u64);
        let error_ms = ((aligner.cursor_frames() - expected_end_frame).abs() as f64) * 1000.0
            / (sample_rate as f64);

        assert!(
            gap_inserted >= (sample_rate as usize / 2) - 500,
            "expected ~500 ms gap silence, got {gap_inserted} frames"
        );
        assert!(
            error_ms < 50.0,
            "fast-clock timeline drift after 2h was {error_ms:.2} ms (must be < 50 ms)"
        );

        // Also verify a device running -120 ppm slow over 2 hours.
        let mut slow_aligner = TimelineAligner::new(0, sample_rate);
        let slow_chunk_ns = 20_000_000.0 * (1.0 + 0.000_120);
        let mut slow_host_ns = 0.0f64;
        for _ in 0..total_chunks {
            slow_aligner.align_packet(slow_host_ns as u64, &samples, &mut out);
            slow_host_ns += slow_chunk_ns;
        }
        let slow_expected = slow_aligner.frame_for_host_time(slow_host_ns as u64);
        let slow_error_ms = ((slow_aligner.cursor_frames() - slow_expected).abs() as f64) * 1000.0
            / (sample_rate as f64);
        assert!(
            slow_error_ms < 50.0,
            "slow-clock timeline drift after 2h was {slow_error_ms:.2} ms (must be < 50 ms)"
        );
    }

    #[test]
    fn normalizes_mono_stereo_interleaved_and_planar_inputs() {
        // 1. Mono f32
        let mono_bytes: Vec<u8> = [0.25f32, -0.5, 1.0]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let mono_fmt = RawPcmFormat {
            sample_rate: 48_000.0,
            channels: 1,
            bits_per_channel: 32,
            bytes_per_frame: 4,
            is_float: true,
            is_signed_int: false,
            is_big_endian: false,
            is_non_interleaved: false,
        };
        let mono = normalize_to_interleaved_f32(
            &[AudioBufferView {
                channels: 1,
                data: &mono_bytes,
            }],
            &mono_fmt,
        );
        assert_eq!(mono, vec![0.25, -0.5, 1.0]);

        // 2. Interleaved stereo i16
        let stereo_bytes: Vec<u8> = [16_384i16, -16_384, 0, 32_767]
            .into_iter()
            .flat_map(i16::to_le_bytes)
            .collect();
        let stereo_fmt = RawPcmFormat {
            sample_rate: 44_100.0,
            channels: 2,
            bits_per_channel: 16,
            bytes_per_frame: 4,
            is_float: false,
            is_signed_int: true,
            is_big_endian: false,
            is_non_interleaved: false,
        };
        let stereo = normalize_to_interleaved_f32(
            &[AudioBufferView {
                channels: 2,
                data: &stereo_bytes,
            }],
            &stereo_fmt,
        );
        assert!((stereo[0] - 0.5).abs() < 1e-4);
        assert!((stereo[1] + 0.5).abs() < 1e-4);
        assert_eq!(stereo[2], 0.0);
        assert!(stereo[3] > 0.99);

        // 3. Planar (non-interleaved) stereo f32
        let left_bytes: Vec<u8> = [0.1f32, 0.3, 0.5]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let right_bytes: Vec<u8> = [-0.2f32, -0.4, -0.6]
            .into_iter()
            .flat_map(f32::to_le_bytes)
            .collect();
        let planar_fmt = RawPcmFormat {
            sample_rate: 48_000.0,
            channels: 2,
            bits_per_channel: 32,
            bytes_per_frame: 4,
            is_float: true,
            is_signed_int: false,
            is_big_endian: false,
            is_non_interleaved: true,
        };
        let planar = normalize_to_interleaved_f32(
            &[
                AudioBufferView {
                    channels: 1,
                    data: &left_bytes,
                },
                AudioBufferView {
                    channels: 1,
                    data: &right_bytes,
                },
            ],
            &planar_fmt,
        );
        assert_eq!(planar, vec![0.1, -0.2, 0.3, -0.4, 0.5, -0.6]);

        let mut downmixed = Vec::new();
        downmix_to_mono_f32(&planar, 2, &mut downmixed);
        assert_eq!(downmixed.len(), 3);
        assert!((downmixed[0] - (-0.05)).abs() < 1e-6);
    }

    #[test]
    fn no_signal_fires_once_per_episode() {
        let mut mic = NoSignalDetector::new(Track::Me, 1_000);
        let zeros_1s = vec![0.0f32; 1_000];
        assert!(mic.observe(&zeros_1s, true).is_none());
        assert!(mic.observe(&zeros_1s, true).is_none());
        let first = mic.observe(&zeros_1s, true);
        assert!(matches!(
            first,
            Some(CaptureWarning {
                track: Track::Me,
                kind: CaptureWarningKind::NoSignal,
                ..
            })
        ));
        // Still silent: must NOT warn again.
        assert!(mic.observe(&zeros_1s, true).is_none());
        assert!(mic.observe(&zeros_1s, true).is_none());

        // Real signal clears the episode.
        assert!(mic.observe(&[0.01f32], true).is_none());
        assert!(mic.observe(&zeros_1s, true).is_none());
        assert!(mic.observe(&zeros_1s, true).is_none());
        assert!(mic.observe(&zeros_1s, true).is_some());

        // System audio does not warn when output device is not running.
        let mut sys = NoSignalDetector::new(Track::Others, 1_000);
        let zeros_15s = vec![0.0f32; 15_000];
        assert!(sys.observe(&zeros_15s, false).is_none());
        assert!(sys.observe(&zeros_15s, true).is_some());
        assert!(sys.observe(&zeros_15s, true).is_none());
    }

    #[test]
    fn drop_accumulator_throttles_to_ten_seconds() {
        let mut acc = DropAccumulator::new(Track::Me);
        acc.add(10);
        let first = acc.poll(1_000).unwrap();
        assert_eq!(first.kind, CaptureWarningKind::FramesDropped);
        assert!(first.message.contains("10"));

        acc.add(5);
        assert!(acc.poll(5_000).is_none());
        acc.add(7);
        let second = acc.poll(11_000).unwrap();
        assert!(second.message.contains("12"));
    }
}

#[cfg(test)]
mod bleed_tests {
    //! Synthetic calls: `Others` is noise shaped into syllables, the echo is it delayed, scaled
    //! and followed by a small tail, and the user is another such voice. Run with `--nocapture`
    //! to see the figures.

    use super::*;

    const RATE: usize = STT_SAMPLE_RATE_HZ as usize;
    const BLOCK: usize = BLEED_BLOCK_SAMPLES;
    const ROOM: f64 = 0.0006;

    struct Noise(u64);

    impl Noise {
        /// Uniform in 0..1 (xorshift).
        fn unit(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 11) as f64 / (1_u64 << 53) as f64
        }

        fn signed(&mut self) -> f64 {
            self.unit() * 2.0 - 1.0
        }

        fn between(&mut self, low: f64, high: f64) -> f64 {
            low + self.unit() * (high - low)
        }

        fn samples(&mut self, low_ms: f64, high_ms: f64) -> usize {
            (self.between(low_ms, high_ms) / 1_000.0 * RATE as f64) as usize
        }
    }

    /// Syllables of 100 to 250 ms with short pauses; a sounding one has about `rms`.
    fn speech(seed: u64, len: usize, rms: f64) -> Vec<f64> {
        let mut noise = Noise(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut out = Vec::with_capacity(len);
        while out.len() < len {
            let syllable = noise.samples(100.0, 250.0);
            // Uniform noise under half a sine has an RMS of its peak over the root of six.
            let peak = rms * 6.0_f64.sqrt() * noise.between(0.6, 1.3);
            for i in 0..syllable {
                let envelope = (std::f64::consts::PI * i as f64 / syllable as f64).sin();
                out.push(noise.signed() * envelope * peak);
            }
            let pause = noise.samples(30.0, 150.0);
            out.extend(std::iter::repeat_n(0.0, pause));
        }
        out.truncate(len);
        out
    }

    /// The echo of `others` as the microphone hears it, with two weaker reflections.
    fn echo(others: &[f64], lag_ms: usize, coupling: f64) -> Vec<f64> {
        let lag = lag_ms * RATE / 1_000;
        let at = |i: usize, delay: usize| i.checked_sub(delay).map_or(0.0, |j| others[j]);
        (0..others.len())
            .map(|i| coupling * (at(i, lag) + 0.2 * at(i, lag + 272) + 0.1 * at(i, lag + 656)))
            .collect()
    }

    fn pcm(signal: &[f64]) -> Vec<i16> {
        signal
            .iter()
            .map(|s| (s * 32_767.0).clamp(-32_768.0, 32_767.0).round() as i16)
            .collect()
    }

    /// The microphone: what it picks up plus a little room noise.
    fn microphone(parts: &[&[f64]], seed: u64) -> Vec<i16> {
        let mut noise = Noise(seed | 1);
        let len = parts[0].len();
        pcm(&(0..len)
            .map(|i| parts.iter().map(|part| part[i]).sum::<f64>() + noise.signed() * ROOM)
            .collect::<Vec<_>>())
    }

    fn gate(on: bool) -> (BleedGate, Arc<AtomicBool>) {
        let enabled = Arc::new(AtomicBool::new(on));
        (
            BleedGate::new(BleedGateConfig::default(), Arc::clone(&enabled)),
            enabled,
        )
    }

    /// As a live recording runs: 10 ms of `Others`, then 10 ms of the microphone.
    fn feed(gate: &mut BleedGate, at: usize, others: &[i16], mic: &[i16], out: &mut Vec<i16>) {
        for (i, (others, mic)) in others.chunks(BLOCK).zip(mic.chunks(BLOCK)).enumerate() {
            let position = (at + i * BLOCK) as i64;
            gate.push_others(position, others);
            gate.push_mic(position, mic, out);
        }
    }

    fn run(others: &[i16], mic: &[i16]) -> Vec<i16> {
        let (mut gate, _) = gate(true);
        let mut out = Vec::new();
        feed(&mut gate, 0, others, mic, &mut out);
        gate.flush(&mut out);
        assert_eq!(out.len(), mic.len());
        out
    }

    fn energy(samples: &[i16]) -> f64 {
        samples.iter().map(|&s| f64::from(s).powi(2)).sum()
    }

    fn db(of: f64, over: f64) -> f64 {
        10.0 * (of.max(1e-9) / over.max(1e-9)).log10()
    }

    /// Level of `out` against `mic` over the blocks where `user` is sounding, in dB.
    fn kept(mic: &[i16], out: &[i16], user: &[f64], from: usize) -> f64 {
        let (mut mic_energy, mut out_energy) = (0.0, 0.0);
        for start in (from..mic.len() - BLOCK).step_by(BLOCK) {
            let rms = (user[start..start + BLOCK]
                .iter()
                .map(|s| s * s)
                .sum::<f64>()
                / BLOCK as f64)
                .sqrt();
            if rms > 0.01 {
                mic_energy += energy(&mic[start..start + BLOCK]);
                out_energy += energy(&out[start..start + BLOCK]);
            }
        }
        assert!(mic_energy > 0.0, "the user never spoke");
        db(out_energy, mic_energy)
    }

    #[test]
    fn pure_echo_is_suppressed_at_any_lag_and_level() {
        for (seed, lag_ms) in [10, 35, 80, 120].into_iter().enumerate() {
            for coupling in [0.1, 0.5, 2.0] {
                let others = speech(seed as u64 + 1, 10 * RATE, 0.08);
                let mic = microphone(&[&echo(&others, lag_ms, coupling)], 7);
                let out = run(&pcm(&others), &mic);
                let from = 3 * RATE;
                let suppression = db(energy(&mic[from..]), energy(&out[from..]));
                eprintln!("echo lag {lag_ms} ms, coupling {coupling}: {suppression:.1} dB down");
                assert!(
                    suppression >= 20.0,
                    "{lag_ms} ms, {coupling}: {suppression}"
                );
            }
        }
    }

    #[test]
    fn the_user_alone_passes_bit_for_bit() {
        // `Others` silent from the start.
        let user = speech(11, 6 * RATE, 0.05);
        let mic = microphone(&[&user], 3);
        assert_eq!(run(&vec![0; mic.len()], &mic), mic);

        // Headphones: `Others` plays all along and none of it reaches the microphone, which has
        // the user talking over it now and then. Nothing must be learnt from that.
        for seed in 0..8 {
            let others = pcm(&speech(100 + seed, 12 * RATE, 0.1));
            let user = speech(200 + seed, 12 * RATE, 0.03);
            let mic = microphone(&[&user], 5 + seed);
            let out = run(&others, &mic);
            let level = kept(&mic, &out, &user, 0);
            eprintln!("headphones, seed {seed}: user kept at {level:.2} dB");
            assert!(level > -0.5, "seed {seed}: {level}");
        }
    }

    #[test]
    fn double_talk_keeps_a_user_6_db_above_the_echo() {
        for (seed, (lag_ms, coupling)) in [(20, 0.3), (45, 1.0), (110, 2.0)].into_iter().enumerate()
        {
            let seed = seed as u64;
            let others = speech(21 + seed, 12 * RATE, 0.06);
            let echoed = echo(&others, lag_ms, coupling);
            // Twice the echo's level: 6 dB. Silent for the first 4 s, while the gate learns.
            let mut user = speech(31 + seed, 12 * RATE, 0.06 * coupling * 2.0);
            user[..4 * RATE].fill(0.0);
            let mic = microphone(&[&echoed, &user], 9);
            let out = run(&pcm(&others), &mic);
            let level = kept(&mic, &out, &user, 4 * RATE);
            eprintln!("double talk, {lag_ms} ms, coupling {coupling}: user kept at {level:.2} dB");
            assert!(level > -1.0, "{lag_ms} ms: {level}");
            // And the gate had learnt the echo before the user spoke. The look-back opens the
            // 50 ms before the user starts, by design, so they are not counted.
            let echo_only = db(
                energy(&mic[2 * RATE..4 * RATE - RATE / 10]),
                energy(&out[2 * RATE..4 * RATE - RATE / 10]),
            );
            assert!(echo_only >= 20.0, "{echo_only}");
        }
    }

    #[test]
    fn a_quiet_user_is_kept_while_others_are_silent() {
        let mut others = speech(41, 9 * RATE, 0.1);
        others[5 * RATE..].fill(0.0);
        let mut user = speech(42, 9 * RATE, 0.006);
        user[..6 * RATE].fill(0.0);
        let mic = microphone(&[&echo(&others, 40, 0.8), &user], 13);
        let out = run(&pcm(&others), &mic);
        assert!(
            db(
                energy(&mic[3 * RATE..5 * RATE]),
                energy(&out[3 * RATE..5 * RATE])
            ) >= 20.0
        );
        // Once the echo is over, every sample is the microphone's own.
        let from = 5 * RATE + RATE / 4;
        assert_eq!(out[from..], mic[from..]);
    }

    #[test]
    fn a_short_word_right_after_an_echo_stretch_keeps_its_start() {
        let stop = 5 * RATE;
        // `Others` ends on a loud, sustained sound, so the predicted echo is high when it stops.
        let mut others = speech(51, 7 * RATE, 0.1);
        let mut noise = Noise(77);
        for sample in &mut others[stop - RATE / 5..stop] {
            *sample = noise.signed() * 0.17;
        }
        others[stop..].fill(0.0);
        for (gap_ms, relative) in [(30, 1.0), (30, 2.0), (80, 1.0), (150, 0.5)] {
            let coupling = 1.0;
            let start = stop + gap_ms * RATE / 1_000;
            let mut user = vec![0.0; others.len()];
            let mut voice = Noise(91);
            for sample in &mut user[start..start + RATE * 3 / 20] {
                *sample = voice.signed() * 0.17 * coupling * relative;
            }
            let mic = microphone(&[&echo(&others, 40, coupling), &user], 15);
            let out = run(&pcm(&others), &mic);
            let first = start..start + RATE / 20;
            let level = db(energy(&out[first.clone()]), energy(&mic[first]));
            eprintln!("word {gap_ms} ms after echo at {relative}x: first 50 ms at {level:.2} dB");
            assert!(level > -1.0, "{gap_ms} ms, {relative}x: {level}");
        }
    }

    #[test]
    fn a_word_over_the_echo_keeps_its_first_syllable() {
        let others = speech(61, 8 * RATE, 0.06);
        let echoed = echo(&others, 60, 0.5);
        let start = 5 * RATE;
        let mut user = vec![0.0; others.len()];
        let mut voice = Noise(19);
        for (i, sample) in user[start..start + RATE / 2].iter_mut().enumerate() {
            // A soft start over 30 ms, then well above the echo.
            let ramp = (i as f64 / (0.03 * RATE as f64)).min(1.0);
            *sample = voice.signed() * ramp * 0.2;
        }
        let mic = microphone(&[&echoed, &user], 23);
        let out = run(&pcm(&others), &mic);
        let first = start + BLOCK..start + RATE / 20;
        let level = db(energy(&out[first.clone()]), energy(&mic[first]));
        eprintln!("word over echo: its first 50 ms at {level:.2} dB");
        assert!(level > -1.0, "{level}");
    }

    #[test]
    fn a_device_change_forgets_the_coupling() {
        let (mut gate, _) = gate(true);
        let mut out = Vec::new();

        // Loud speakers.
        let others = speech(71, 5 * RATE, 0.05);
        let mic = microphone(&[&echo(&others, 40, 2.0)], 1);
        feed(&mut gate, 0, &pcm(&others), &mic, &mut out);
        assert!(
            gate.coupling.is_some_and(|c| c > 1.0),
            "{:?}",
            gate.coupling
        );

        gate.flush(&mut out);
        gate.reset_echo_path();
        assert_eq!((gate.coupling, gate.lag), (None, None));

        // Then quiet ones, and a user well below what the old echo was.
        let others = speech(72, 8 * RATE, 0.05);
        let mut user = speech(73, 8 * RATE, 0.02);
        user[..4 * RATE].fill(0.0);
        let echoed = echo(&others, 70, 0.1);
        let mic = microphone(&[&echoed, &user], 2);
        let before = out.len();
        feed(&mut gate, 5 * RATE, &pcm(&others), &mic, &mut out);
        gate.flush(&mut out);
        let after = &out[before..];
        assert_eq!(after.len(), mic.len());
        let learnt = db(
            energy(&mic[2 * RATE..4 * RATE - RATE / 10]),
            energy(&after[2 * RATE..4 * RATE - RATE / 10]),
        );
        let level = kept(&mic, after, &user, 4 * RATE);
        eprintln!("after a device change: echo {learnt:.1} dB down, user kept at {level:.2} dB");
        assert!(learnt >= 20.0 && level > -1.0);
    }

    #[test]
    fn switching_on_and_off_mid_recording_takes_effect_at_once_and_loses_nothing() {
        let others = speech(81, 12 * RATE, 0.1);
        let mic = microphone(&[&echo(&others, 40, 0.6)], 4);
        let others = pcm(&others);
        let (mut gate, enabled) = gate(false);
        let mut out = Vec::new();

        // Off: unchanged, and nothing held back.
        for at in (0..4 * RATE).step_by(BLOCK) {
            gate.push_others(at as i64, &others[at..at + BLOCK]);
            gate.push_mic(at as i64, &mic[at..at + BLOCK], &mut out);
            assert_eq!(out.len(), at + BLOCK);
        }
        assert_eq!(out[..], mic[..4 * RATE]);

        enabled.store(true, Ordering::Relaxed);
        feed(
            &mut gate,
            4 * RATE,
            &others[4 * RATE..8 * RATE],
            &mic[4 * RATE..8 * RATE],
            &mut out,
        );
        assert!(
            db(
                energy(&mic[6 * RATE..7 * RATE]),
                energy(&out[6 * RATE..7 * RATE])
            ) >= 20.0
        );

        // Some samples wait in the gate; switching off lets them all out unchanged.
        let held_from = out.len();
        assert!(held_from < 8 * RATE, "nothing was waiting");
        enabled.store(false, Ordering::Relaxed);
        gate.push_mic(8 * RATE as i64, &mic[8 * RATE..8 * RATE + BLOCK], &mut out);
        assert_eq!(out.len(), 8 * RATE + BLOCK);
        assert_eq!(out[held_from..], mic[held_from..8 * RATE + BLOCK]);
    }

    #[test]
    fn others_missing_late_or_gapped_delay_a_block_by_60_ms_at_most() {
        let user = speech(91, 4 * RATE, 0.05);
        let mic = microphone(&[&user], 6);
        let bound = 6 * BLOCK + BLOCK;

        // Nothing at all: the first blocks wait 60 ms once, then none waits.
        let (mut gate_, _) = gate(true);
        let mut out = Vec::new();
        for at in (0..mic.len()).step_by(BLOCK) {
            gate_.push_mic(at as i64, &mic[at..at + BLOCK], &mut out);
            assert!(at + BLOCK - out.len() <= bound);
            if at >= 10 * BLOCK {
                assert_eq!(out.len(), at + BLOCK, "waited again at {at}");
            }
        }
        assert_eq!(out, mic);

        // Told that the other track is silent: at once, from the first block on.
        let (mut gate_, _) = gate(true);
        let mut out = Vec::new();
        for at in (0..mic.len()).step_by(BLOCK) {
            gate_.others_silent_until((at + BLOCK) as i64);
            gate_.push_mic(at as i64, &mic[at..at + BLOCK], &mut out);
            assert_eq!(out.len(), at + BLOCK);
        }
        assert_eq!(out, mic);

        // Late by 80 ms, with a second missing in the middle: bounded all the way.
        let others = speech(92, mic.len(), 0.1);
        let echoed = microphone(&[&echo(&others, 40, 0.5)], 8);
        let others = pcm(&others);
        let (mut gate_, _) = gate(true);
        let mut out = Vec::new();
        for at in (0..mic.len()).step_by(BLOCK) {
            let late = at.checked_sub(8 * BLOCK);
            if let Some(late) = late.filter(|late| !(RATE..2 * RATE).contains(late)) {
                gate_.push_others(late as i64, &others[late..late + BLOCK]);
            }
            gate_.push_mic(at as i64, &echoed[at..at + BLOCK], &mut out);
            // Waiting for `Others`, plus the look-back while closed.
            assert!(at + BLOCK - out.len() <= bound + 5 * BLOCK, "at {at}");
        }
        gate_.flush(&mut out);
        assert_eq!(out.len(), echoed.len());
    }

    #[test]
    fn every_sample_comes_out_once_and_in_order() {
        let others = speech(95, 20 * RATE, 0.1);
        let mic = microphone(&[&echo(&others, 50, 0.7), &speech(96, 20 * RATE, 0.02)], 97);
        let others = pcm(&others);
        let (mut gate, enabled) = gate(true);
        let mic_capacity = gate.mic.capacity();
        let decided_capacity = gate.decided.capacity();
        let mut noise = Noise(12_345);
        let mut out = Vec::new();
        let (mut at, mut jump) = (0, 0_i64);
        while at < mic.len() {
            let len = (noise.between(1.0, 700.0) as usize).min(mic.len() - at);
            if noise.unit() < 0.02 {
                enabled.fetch_xor(true, Ordering::Relaxed);
            }
            if noise.unit() < 0.02 {
                // A jump of the timeline, announced or not.
                jump += 16_000;
                if noise.unit() < 0.5 {
                    gate.flush(&mut out);
                    assert_eq!(out.len(), at, "a flush leaves nothing behind");
                }
            }
            // A sample or two of converter jitter.
            let position = at as i64 + jump + (noise.between(-2.0, 3.0) as i64);
            gate.push_others(position, &others[at..at + len]);
            gate.push_mic(position, &mic[at..at + len], &mut out);
            at += len;
            assert!(out.len() <= at);
        }
        gate.flush(&mut out);
        assert_eq!(out.len(), mic.len());
        for (i, (&out, &mic)) in out.iter().zip(&mic).enumerate() {
            let same_way = i32::from(out) * i32::from(mic) >= 0;
            assert!(
                same_way && out.unsigned_abs() <= mic.unsigned_abs(),
                "sample {i}"
            );
        }
        // Constant memory: the queues never grew.
        assert_eq!(gate.mic.capacity(), mic_capacity);
        assert_eq!(gate.decided.capacity(), decided_capacity);
    }

    #[test]
    fn the_gain_ramps_instead_of_clicking() {
        // A constant microphone level shows the gain itself.
        let others = speech(98, 6 * RATE, 0.1);
        let echoed = echo(&others, 40, 0.5);
        let mic = microphone(&[&echoed], 99);
        let out = run(&pcm(&others), &mic);
        let mut previous: Option<f64> = None;
        for (&out, &mic) in out.iter().zip(&mic) {
            if mic.unsigned_abs() < 2_000 {
                previous = None;
                continue;
            }
            let gain = f64::from(out) / f64::from(mic);
            if let Some(previous) = previous {
                assert!(
                    (gain - previous).abs() < 0.03,
                    "a step from {previous} to {gain}"
                );
            }
            previous = Some(gain);
        }
    }

    #[test]
    fn a_finished_recording_is_gated_the_same_way_in_pieces() {
        let others = speech(101, 20 * RATE, 0.1);
        let mic = microphone(
            &[&echo(&others, 40, 0.6), &speech(102, 20 * RATE, 0.02)],
            103,
        );
        let others = pcm(&others);
        let live = run(&others, &mic);

        let mut reads = Vec::new();
        let mut gated = GatedRecording::new(|from: usize, len: usize| {
            reads.push(from);
            let end = (from + len).min(mic.len());
            let from = from.min(end);
            Ok((mic[from..end].to_vec(), others[from..end].to_vec()))
        });
        // Overlapping pieces, as the local transcriber asks for them.
        let mut whole = Vec::new();
        let mut from = 0;
        loop {
            let piece = gated.samples(from, 5 * RATE).unwrap();
            assert!(gated.ready.len() <= 5 * RATE + 2 * GATED_STEP_SAMPLES);
            if piece.len() < 5 * RATE {
                whole.extend_from_slice(&piece);
                break;
            }
            whole.extend_from_slice(&piece[..4 * RATE]);
            from += 4 * RATE;
        }
        drop(gated);
        assert_eq!(whole.len(), mic.len());
        // The same decisions as live, to within the blocks around each change.
        let differing = whole
            .chunks(BLOCK)
            .zip(live.chunks(BLOCK))
            .filter(|(a, b)| a != b)
            .count();
        assert!(
            differing * 100 < mic.len() / BLOCK,
            "{differing} blocks differ"
        );
        assert!(db(energy(&mic[5 * RATE..]), energy(&whole[5 * RATE..])) > 3.0);
        // Both channels were read once, from start to end.
        assert!(
            reads
                .windows(2)
                .all(|pair| pair[1] == pair[0] + GATED_STEP_SAMPLES)
        );
    }
}
