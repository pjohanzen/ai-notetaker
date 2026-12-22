//! Pure, safe audio processing helpers: ring buffer plumbing, format normalization,
//! meeting-clock alignment with drift correction, level metering, silence gating,
//! exact-zero detection, and dropped-frame throttling.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use ringbuf::HeapRb;
use ringbuf::traits::{Consumer, Observer, Producer, Raw, Split};
use ringbuf::wrap::CachingCons;
use ringbuf::wrap::CachingProd;

use crate::contracts::{
    AudioFrame, CaptureWarning, CaptureWarningKind, LEVEL_EVENT_INTERVAL_MS, LevelEvent,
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
