//! Microphone and system audio capture. Owned by `macos-audio`.
//!
//! Targets macOS 14.2 and later using HAL input IOProc (`Me`) and a private Core Audio
//! process tap + aggregate device (`Others`). All DSP, clock alignment, silence gating,
//! metering, and `.m4a` encoding run on a single worker thread so the IOProcs stay
//! lock-free and allocation-free.

mod converter;
mod dsp;
mod hal;
mod permissions;
#[cfg(test)]
mod qa4_tests;
pub mod reader;
mod writer;

pub(crate) use dsp::GatedRecording;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;

use crate::contracts::{
    AppError, AppResult, AudioFrame, BoxFuture, CaptureConfig, CaptureMode, CaptureOutputs,
    CaptureSummary, CaptureWarning, CaptureWarningKind, LevelEvent, PermissionReport,
    PermissionState, PrivacyPane, STT_SAMPLE_RATE_HZ, Track,
};

use converter::PcmConverter;
use dsp::{
    BleedGate, BleedGateConfig, DropAccumulator, LevelMeter, MAX_RECORDING_QUEUE_FRAMES,
    NoSignalDetector, RECORDING_SAMPLE_RATE_HZ, RingConsumer, SilenceGate, TRACK_FLUSH_LAG_MS,
    TimelineAligner, downmix_to_mono_f32, interleave_stereo,
};
use hal::{
    DefaultDeviceListener, MicSource, SystemTapSource, current_host_time_ns,
    is_device_running_somewhere,
};
use writer::M4aWriter;

/// The default input and output device names, when each device can be queried.
pub fn default_device_names() -> (Option<String>, Option<String>) {
    hal::default_device_names()
}

const WORKER_TICK: Duration = Duration::from_millis(20);
const REBUILD_RETRY_INTERVAL: Duration = Duration::from_millis(500);
/// Gaps larger than this skip resampling zeros for STT and advance the gate clock directly.
const STT_GAP_RESET_FRAMES: usize = RECORDING_SAMPLE_RATE_HZ as usize; // 1 s

/// A running capture. Dropping it without calling [`Capture::stop`] must still release
/// every Core Audio object and finalize the recording file.
pub struct Capture {
    stop_flag: Arc<AtomicBool>,
    elapsed_ms: Arc<AtomicI64>,
    worker: Option<JoinHandle<AppResult<CaptureSummary>>>,
}

/// Whether this capture mode opens the system-audio process tap. Only full meetings do; a
/// voice memo is microphone-only and never touches `SystemTapSource`.
fn uses_system_tap(mode: CaptureMode) -> bool {
    matches!(mode, CaptureMode::Meeting)
}

impl Capture {
    /// Starts the configured tracks. A full meeting records both; a voice memo records the
    /// microphone only and never touches the system-audio tap.
    pub fn start(config: CaptureConfig, outputs: CaptureOutputs) -> AppResult<Self> {
        let CaptureConfig {
            recording_path,
            echo_suppression,
            mode,
        } = config;
        let writer = M4aWriter::create(&recording_path)?;
        let device_listener = DefaultDeviceListener::register()?;
        let t0_ns = current_host_time_ns();

        // Open the microphone before spawning the worker so any failure fails `start` loudly
        // and tears down already-created Core Audio objects via Drop.
        let mic = MicSource::open()?;
        let mic_state = TrackState::new(Track::Me, t0_ns, mic.format.sample_rate)?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let elapsed_ms = Arc::new(AtomicI64::new(0));
        let worker_stop = Arc::clone(&stop_flag);
        let worker_elapsed = Arc::clone(&elapsed_ms);

        let worker = if uses_system_tap(mode) {
            let system = SystemTapSource::open()?;
            let sys_state = TrackState::new(Track::Others, t0_ns, system.format.sample_rate)?;
            let bleed = BleedGate::new(BleedGateConfig::default(), echo_suppression);
            thread::Builder::new()
                .name("audio-capture".into())
                .spawn(move || {
                    run_worker(
                        recording_path,
                        t0_ns,
                        writer,
                        device_listener,
                        mic,
                        system,
                        mic_state,
                        sys_state,
                        bleed,
                        outputs,
                        worker_stop,
                        worker_elapsed,
                    )
                })
                .map_err(|error| {
                    AppError::Audio(format!("Could not spawn audio worker thread: {error}"))
                })?
        } else {
            let CaptureOutputs {
                mic_frames,
                system_frames,
                on_level,
                on_warning,
            } = outputs;
            // Mic-only mode never records or streams system audio. Drop the sender now so
            // any downstream receiver ends immediately.
            drop(system_frames);
            let outputs = MicOnlyOutputs {
                mic_frames,
                on_level,
                on_warning,
            };
            // There is no `Others` track to gate against, so the speaker-bleed gate stays off.
            let bleed =
                BleedGate::new(BleedGateConfig::default(), Arc::new(AtomicBool::new(false)));
            thread::Builder::new()
                .name("audio-capture".into())
                .spawn(move || {
                    run_mic_only_worker(
                        recording_path,
                        t0_ns,
                        writer,
                        device_listener,
                        mic,
                        mic_state,
                        bleed,
                        outputs,
                        worker_stop,
                        worker_elapsed,
                    )
                })
                .map_err(|error| {
                    AppError::Audio(format!("Could not spawn audio worker thread: {error}"))
                })?
        };

        Ok(Self {
            stop_flag,
            elapsed_ms,
            worker: Some(worker),
        })
    }

    pub fn elapsed_ms(&self) -> i64 {
        self.elapsed_ms.load(Ordering::Relaxed)
    }

    /// Stops both tracks, closes the frame channels, and finalizes the `.m4a`. Blocking.
    pub fn stop(mut self) -> AppResult<CaptureSummary> {
        self.stop_flag.store(true, Ordering::Release);
        let handle = self
            .worker
            .take()
            .ok_or_else(|| AppError::Audio("Capture worker already stopped.".into()))?;
        handle
            .join()
            .map_err(|_| AppError::Audio("Capture worker thread panicked.".into()))?
    }
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Some(handle) = self.worker.take() {
            self.stop_flag.store(true, Ordering::Release);
            let _ = handle.join();
        }
    }
}

/// A live microphone-only PCM stream for dictation. Writes no file and finalizes cleanly on
/// [`MicStream::stop`] or `Drop`.
pub struct MicStream {
    stop_flag: Arc<AtomicBool>,
    elapsed_ms: Arc<AtomicI64>,
    worker: Option<JoinHandle<AppResult<()>>>,
}

impl MicStream {
    pub fn elapsed_ms(&self) -> i64 {
        self.elapsed_ms.load(Ordering::Relaxed)
    }

    /// Stops the microphone worker, closes the frame channel, and waits for teardown.
    pub fn stop(mut self) -> AppResult<()> {
        self.stop_flag.store(true, Ordering::Release);
        let handle = self
            .worker
            .take()
            .ok_or_else(|| AppError::Audio("Mic stream worker already stopped.".into()))?;
        handle
            .join()
            .map_err(|_| AppError::Audio("Mic stream worker thread panicked.".into()))?
    }
}

impl Drop for MicStream {
    fn drop(&mut self) {
        if let Some(handle) = self.worker.take() {
            self.stop_flag.store(true, Ordering::Release);
            let _ = handle.join();
        }
    }
}

/// Starts a bounded microphone-only stream that delivers gated 16 kHz PCM frames and writes
/// nothing to disk.
pub fn start_mic_stream(mic_frames: mpsc::Sender<AudioFrame>) -> AppResult<MicStream> {
    let device_listener = DefaultDeviceListener::register()?;
    let t0_ns = current_host_time_ns();
    let mic = MicSource::open()?;
    let mic_state = TrackState::new(Track::Me, t0_ns, mic.format.sample_rate)?;
    let bleed = BleedGate::new(BleedGateConfig::default(), Arc::new(AtomicBool::new(false)));
    let stop_flag = Arc::new(AtomicBool::new(false));
    let elapsed_ms = Arc::new(AtomicI64::new(0));
    let worker_stop = Arc::clone(&stop_flag);
    let worker_elapsed = Arc::clone(&elapsed_ms);

    let worker = thread::Builder::new()
        .name("mic-stream".into())
        .spawn(move || {
            run_mic_stream_worker(
                t0_ns,
                device_listener,
                mic,
                mic_state,
                bleed,
                mic_frames,
                worker_stop,
                worker_elapsed,
            )
        })
        .map_err(|error| {
            AppError::Audio(format!("Could not spawn mic stream worker thread: {error}"))
        })?;

    Ok(MicStream {
        stop_flag,
        elapsed_ms,
        worker: Some(worker),
    })
}

/// Current permissions, without prompting.
pub fn permissions() -> PermissionReport {
    permissions::permissions()
}

/// Prompts for whichever permission has not been decided, then reports both.
pub fn request_permissions() -> BoxFuture<'static, AppResult<PermissionReport>> {
    permissions::request_permissions()
}

/// Requests microphone access only, never system audio or Screen Recording.
pub fn request_mic_permission() -> BoxFuture<'static, AppResult<PermissionState>> {
    permissions::request_mic_permission()
}

/// Opens the matching Privacy & Security page in System Settings.
pub fn open_privacy_settings(pane: PrivacyPane) -> AppResult<()> {
    permissions::open_privacy_settings(pane)
}

struct TrackState {
    track: Track,
    aligner: TimelineAligner,
    rec_converter: Option<PcmConverter>,
    stt_converter: PcmConverter,
    gate: SilenceGate,
    no_signal: NoSignalDetector,
    drops: DropAccumulator,
    rec_queue: VecDeque<f32>,
    raw_buf: Vec<f32>,
    mono_buf: Vec<f32>,
    resampled_buf: Vec<f32>,
    aligned_buf: Vec<f32>,
    stt_i16_buf: Vec<i16>,
    /// What the speaker-bleed gate let through. Used on the microphone's track only.
    bleed_out: Vec<i16>,
    frames_out: Vec<AudioFrame>,
    pending_rebuild: bool,
    last_rebuild_attempt: Option<Instant>,
    rebuild_warned: bool,
}

impl TrackState {
    fn new(track: Track, t0_ns: u64, src_rate: f64) -> AppResult<Self> {
        let rec_converter = build_rec_converter(src_rate)?;
        let stt_converter = PcmConverter::new_i16(
            f64::from(RECORDING_SAMPLE_RATE_HZ),
            f64::from(STT_SAMPLE_RATE_HZ),
        )?;
        Ok(Self {
            track,
            aligner: TimelineAligner::new(t0_ns, RECORDING_SAMPLE_RATE_HZ),
            rec_converter,
            stt_converter,
            gate: SilenceGate::new(),
            no_signal: NoSignalDetector::new(track, src_rate.round().max(1.0) as u32),
            drops: DropAccumulator::new(track),
            rec_queue: VecDeque::with_capacity(MAX_RECORDING_QUEUE_FRAMES / 4),
            raw_buf: Vec::with_capacity(4_096),
            mono_buf: Vec::with_capacity(4_096),
            resampled_buf: Vec::with_capacity(4_096),
            aligned_buf: Vec::with_capacity(8_192),
            stt_i16_buf: Vec::with_capacity(4_096),
            bleed_out: Vec::with_capacity(4_096),
            frames_out: Vec::with_capacity(16),
            pending_rebuild: false,
            last_rebuild_attempt: None,
            rebuild_warned: false,
        })
    }

    fn on_device_rebuilt(&mut self, new_src_rate: f64) -> AppResult<()> {
        self.rec_converter = build_rec_converter(new_src_rate)?;
        self.stt_converter.reset();
        self.no_signal
            .set_sample_rate(new_src_rate.round().max(1.0) as u32);
        self.pending_rebuild = false;
        self.last_rebuild_attempt = None;
        self.rebuild_warned = false;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn drain_consumer(
        &mut self,
        consumer: &mut RingConsumer,
        active_for_no_signal: bool,
        meter: &mut LevelMeter,
        bleed: &mut BleedGate,
        sender: &mpsc::Sender<AudioFrame>,
        on_warning: &(dyn Fn(CaptureWarning) + Send),
    ) -> AppResult<()> {
        let dropped = consumer.take_dropped();
        if dropped > 0 {
            self.drops.add(dropped);
        }

        let channels = consumer.channels();
        while let Some(meta) = consumer.pop_packet(&mut self.raw_buf) {
            downmix_to_mono_f32(&self.raw_buf, channels, &mut self.mono_buf);
            if let Some(warning) = self.no_signal.observe(&self.mono_buf, active_for_no_signal) {
                on_warning(warning);
            }

            let mono_48k: &[f32] = if let Some(conv) = self.rec_converter.as_mut() {
                conv.convert_f32(&self.mono_buf, &mut self.resampled_buf)?;
                &self.resampled_buf
            } else {
                &self.mono_buf
            };
            if mono_48k.is_empty() {
                continue;
            }

            let aligned =
                self.aligner
                    .align_packet(meta.host_time_ns, mono_48k, &mut self.aligned_buf);
            if aligned.total_emitted_frames == 0 {
                continue;
            }

            meter.observe(self.track, &self.aligned_buf);
            self.rec_queue.extend(self.aligned_buf.iter().copied());

            // Send aligned 48 kHz audio through the persistent 16 kHz i16 STT converter.
            if aligned.gap_silence_frames > STT_GAP_RESET_FRAMES {
                self.stt_converter.reset();
                let gap_16k = (aligned.gap_silence_frames * STT_SAMPLE_RATE_HZ as usize)
                    / RECORDING_SAMPLE_RATE_HZ as usize;
                let gap_end = self.aligner.cursor_frames()
                    - (aligned.total_emitted_frames - aligned.gap_silence_frames) as i64;
                self.skip_silence(gap_16k, stt_position(gap_end), bleed, sender);
                self.convert_and_send_stt(aligned.gap_silence_frames, bleed, sender)?;
            } else {
                self.convert_and_send_stt(0, bleed, sender)?;
            }
        }
        Ok(())
    }

    fn convert_and_send_stt(
        &mut self,
        start_offset: usize,
        bleed: &mut BleedGate,
        sender: &mpsc::Sender<AudioFrame>,
    ) -> AppResult<()> {
        let samples_48k = match self.aligned_buf.get(start_offset..) {
            Some(slice) if !slice.is_empty() => slice,
            _ => return Ok(()),
        };
        self.stt_converter
            .convert_i16(samples_48k, &mut self.stt_i16_buf)?;
        if self.stt_i16_buf.is_empty() {
            return Ok(());
        }
        // Where these samples lie in the meeting, by the aligner's clock: the silence gate's own
        // count loses a little at each converter reset, and the two tracks reset at different
        // times. The converter holds back as much on both.
        let position = stt_position(self.aligner.cursor_frames()) - self.stt_i16_buf.len() as i64;
        match self.track {
            Track::Me => {
                self.bleed_out.clear();
                bleed.push_mic(position, &self.stt_i16_buf, &mut self.bleed_out);
                self.gate.push(&self.bleed_out, &mut self.frames_out);
            }
            Track::Others => {
                bleed.push_others(position, &self.stt_i16_buf);
                self.gate.push(&self.stt_i16_buf, &mut self.frames_out);
            }
        }
        self.send_frames(sender);
        Ok(())
    }

    fn send_frames(&mut self, sender: &mpsc::Sender<AudioFrame>) {
        for frame in self.frames_out.drain(..) {
            let sample_count = frame.samples.len() as u64;
            if let Err(TrySendError::Full(_)) = sender.try_send(frame) {
                self.drops.add(sample_count);
            }
        }
    }

    /// Sends on whatever the microphone still has waiting in the speaker-bleed gate. A no-op on
    /// the other track.
    fn flush_bleed(&mut self, bleed: &mut BleedGate, sender: &mpsc::Sender<AudioFrame>) {
        if self.track != Track::Me {
            return;
        }
        self.bleed_out.clear();
        bleed.flush(&mut self.bleed_out);
        self.gate.push(&self.bleed_out, &mut self.frames_out);
        self.send_frames(sender);
    }

    /// Moves the STT timeline over silence that is not sent. What waits in the bleed gate lies
    /// before the jump, so it leaves first; the gate learns that `Others` was quiet until `end`.
    fn skip_silence(
        &mut self,
        samples_16k: usize,
        end: i64,
        bleed: &mut BleedGate,
        sender: &mpsc::Sender<AudioFrame>,
    ) {
        match self.track {
            Track::Me => self.flush_bleed(bleed, sender),
            Track::Others => bleed.others_silent_until(end),
        }
        self.gate.advance_silence(samples_16k);
    }

    fn pad_silence_to_frame(
        &mut self,
        target_frame: i64,
        min_lag_frames: i64,
        bleed: &mut BleedGate,
        sender: &mpsc::Sender<AudioFrame>,
    ) {
        let padded = self.aligner.pad_silence_to(target_frame, min_lag_frames);
        if padded > 0 {
            self.rec_queue.extend(std::iter::repeat_n(0.0f32, padded));
            self.stt_converter.reset();
            let gap_16k =
                (padded * STT_SAMPLE_RATE_HZ as usize) / RECORDING_SAMPLE_RATE_HZ as usize;
            let end = stt_position(self.aligner.cursor_frames());
            self.skip_silence(gap_16k, end, bleed, sender);
        }
    }
}

/// The 16 kHz sample that a 48 kHz frame of the meeting timeline falls on.
fn stt_position(frame: i64) -> i64 {
    frame * i64::from(STT_SAMPLE_RATE_HZ) / i64::from(RECORDING_SAMPLE_RATE_HZ)
}

fn build_rec_converter(src_rate: f64) -> AppResult<Option<PcmConverter>> {
    if (src_rate - f64::from(RECORDING_SAMPLE_RATE_HZ)).abs() < 0.5 {
        Ok(None)
    } else {
        Ok(Some(PcmConverter::new_f32(
            src_rate,
            f64::from(RECORDING_SAMPLE_RATE_HZ),
        )?))
    }
}

#[allow(clippy::too_many_arguments)]
fn run_worker(
    recording_path: PathBuf,
    t0_ns: u64,
    mut writer: M4aWriter,
    device_listener: DefaultDeviceListener,
    mic: MicSource,
    system: SystemTapSource,
    mut mic_state: TrackState,
    mut sys_state: TrackState,
    mut bleed: BleedGate,
    outputs: CaptureOutputs,
    stop_flag: Arc<AtomicBool>,
    elapsed_ms: Arc<AtomicI64>,
) -> AppResult<CaptureSummary> {
    let mut mic = Some(mic);
    let mut system = Some(system);
    let result = run_worker_inner(
        t0_ns,
        &mut writer,
        &device_listener,
        &mut mic,
        &mut system,
        &mut mic_state,
        &mut sys_state,
        &mut bleed,
        &outputs,
        &stop_flag,
        &elapsed_ms,
    );

    // Tear down all Core Audio objects in reverse order before draining final buffers.
    drop(system);
    drop(mic);
    drop(device_listener);

    // Drop the frame senders so downstream STT streams flush and terminate cleanly.
    let CaptureOutputs {
        mic_frames,
        system_frames,
        on_level: _,
        on_warning: _,
    } = outputs;
    drop(mic_frames);
    drop(system_frames);

    let frames_written = match writer.finish() {
        Ok(frames) => frames,
        Err(finish_err) => {
            if let Err(work_err) = result {
                return Err(work_err);
            }
            return Err(finish_err);
        }
    };
    result?;

    let duration_ms =
        ((frames_written as f64) * 1000.0 / f64::from(RECORDING_SAMPLE_RATE_HZ)).round() as i64;
    Ok(CaptureSummary {
        duration_ms,
        recording_path,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_worker_inner(
    t0_ns: u64,
    writer: &mut M4aWriter,
    device_listener: &DefaultDeviceListener,
    mic: &mut Option<MicSource>,
    system: &mut Option<SystemTapSource>,
    mic_state: &mut TrackState,
    sys_state: &mut TrackState,
    bleed: &mut BleedGate,
    outputs: &CaptureOutputs,
    stop_flag: &AtomicBool,
    elapsed_ms: &AtomicI64,
) -> AppResult<()> {
    let mut meter = LevelMeter::new(0);
    let mut left_chunk = Vec::with_capacity(4_096);
    let mut right_chunk = Vec::with_capacity(4_096);
    let mut stereo_buf = Vec::with_capacity(8_192);
    let min_lag_frames = (i64::from(RECORDING_SAMPLE_RATE_HZ) * TRACK_FLUSH_LAG_MS) / 1000;

    let mut mic_opt = mic.take();
    let mut sys_opt = system.take();

    let loop_result = (|| -> AppResult<()> {
        while !stop_flag.load(Ordering::Acquire) {
            if device_listener.take_mic_changed() {
                mic_state.pending_rebuild = true;
                mic_state.rebuild_warned = false;
            }
            if device_listener.take_sys_changed() {
                sys_state.pending_rebuild = true;
                sys_state.rebuild_warned = false;
            }

            if mic_state.pending_rebuild && can_retry_rebuild(mic_state) {
                mic_state.last_rebuild_attempt = Some(Instant::now());
                // Stop old IOProc, drain buffered samples, and destroy before opening new device.
                if let Some(mut old) = mic_opt.take() {
                    old.stop_io();
                    let _ = mic_state.drain_consumer(
                        &mut old.consumer,
                        true,
                        &mut meter,
                        bleed,
                        &outputs.mic_frames,
                        &*outputs.on_warning,
                    );
                }
                mic_state.flush_bleed(bleed, &outputs.mic_frames);
                // Another microphone hears the speakers differently.
                bleed.reset_echo_path();
                match MicSource::open() {
                    Ok(new_mic) => {
                        if let Err(err) = mic_state.on_device_rebuilt(new_mic.format.sample_rate) {
                            (outputs.on_warning)(CaptureWarning {
                                track: Track::Me,
                                kind: CaptureWarningKind::DeviceChanged,
                                message: format!("Microphone changed, but converter failed: {err}"),
                            });
                        } else {
                            mic_opt = Some(new_mic);
                            (outputs.on_warning)(CaptureWarning {
                                track: Track::Me,
                                kind: CaptureWarningKind::DeviceChanged,
                                message: "Switched to the new default microphone.".into(),
                            });
                        }
                    }
                    Err(err) => {
                        if !mic_state.rebuild_warned {
                            mic_state.rebuild_warned = true;
                            (outputs.on_warning)(CaptureWarning {
                                track: Track::Me,
                                kind: CaptureWarningKind::DeviceChanged,
                                message: format!("Microphone changed; retrying capture: {err}"),
                            });
                        }
                    }
                }
            }

            if sys_state.pending_rebuild && can_retry_rebuild(sys_state) {
                sys_state.last_rebuild_attempt = Some(Instant::now());
                // Stop old IOProc, drain buffered samples, and tear down IOProc -> AggregateDevice -> Tap.
                if let Some(mut old) = sys_opt.take() {
                    old.stop_io();
                    let running = is_device_running_somewhere(old.output_device_id);
                    let _ = sys_state.drain_consumer(
                        &mut old.consumer,
                        running,
                        &mut meter,
                        bleed,
                        &outputs.system_frames,
                        &*outputs.on_warning,
                    );
                }
                // Headphones in or out: what was learnt about the echo is void.
                bleed.reset_echo_path();
                match SystemTapSource::open() {
                    Ok(new_sys) => {
                        if let Err(err) = sys_state.on_device_rebuilt(new_sys.format.sample_rate) {
                            (outputs.on_warning)(CaptureWarning {
                                track: Track::Others,
                                kind: CaptureWarningKind::DeviceChanged,
                                message: format!(
                                    "Output device changed, but converter failed: {err}"
                                ),
                            });
                        } else {
                            sys_opt = Some(new_sys);
                            (outputs.on_warning)(CaptureWarning {
                                track: Track::Others,
                                kind: CaptureWarningKind::DeviceChanged,
                                message: "Switched system audio to the new output device.".into(),
                            });
                        }
                    }
                    Err(err) => {
                        if !sys_state.rebuild_warned {
                            sys_state.rebuild_warned = true;
                            (outputs.on_warning)(CaptureWarning {
                                track: Track::Others,
                                kind: CaptureWarningKind::DeviceChanged,
                                message: format!("Output device changed; retrying capture: {err}"),
                            });
                        }
                    }
                }
            }

            // System audio first: the bleed gate compares the microphone with it.
            if let Some(src) = sys_opt.as_mut() {
                let output_running = is_device_running_somewhere(src.output_device_id);
                sys_state.drain_consumer(
                    &mut src.consumer,
                    output_running,
                    &mut meter,
                    bleed,
                    &outputs.system_frames,
                    &*outputs.on_warning,
                )?;
            }
            if let Some(src) = mic_opt.as_mut() {
                mic_state.drain_consumer(
                    &mut src.consumer,
                    true,
                    &mut meter,
                    bleed,
                    &outputs.mic_frames,
                    &*outputs.on_warning,
                )?;
            }

            let now_ns = current_host_time_ns();
            let now_ms = now_ns.saturating_sub(t0_ns) as i64 / 1_000_000;
            elapsed_ms.store(now_ms, Ordering::Relaxed);

            // Pad any quiet/rebuilding track so the recording timeline tracks meeting time.
            let now_frame = mic_state.aligner.frame_for_host_time(now_ns);
            let flush_target = now_frame.saturating_sub(min_lag_frames);
            sys_state.pad_silence_to_frame(
                flush_target,
                min_lag_frames,
                bleed,
                &outputs.system_frames,
            );
            mic_state.pad_silence_to_frame(
                flush_target,
                min_lag_frames,
                bleed,
                &outputs.mic_frames,
            );

            // Enforce constant memory if one track somehow surged ahead of the other.
            if mic_state.rec_queue.len() > MAX_RECORDING_QUEUE_FRAMES {
                let deficit = mic_state.rec_queue.len() - sys_state.rec_queue.len();
                if deficit > 0 {
                    sys_state
                        .rec_queue
                        .extend(std::iter::repeat_n(0.0f32, deficit));
                }
            }
            if sys_state.rec_queue.len() > MAX_RECORDING_QUEUE_FRAMES {
                let deficit = sys_state.rec_queue.len() - mic_state.rec_queue.len();
                if deficit > 0 {
                    mic_state
                        .rec_queue
                        .extend(std::iter::repeat_n(0.0f32, deficit));
                }
            }

            write_common_stereo(
                writer,
                &mut mic_state.rec_queue,
                &mut sys_state.rec_queue,
                &mut left_chunk,
                &mut right_chunk,
                &mut stereo_buf,
            )?;

            if let Some(level) = meter.poll(now_ms) {
                (outputs.on_level)(level);
            }
            if let Some(warning) = mic_state.drops.poll(now_ms) {
                (outputs.on_warning)(warning);
            }
            if let Some(warning) = sys_state.drops.poll(now_ms) {
                (outputs.on_warning)(warning);
            }

            thread::sleep(WORKER_TICK);
        }
        Ok(())
    })();

    // Stop IOProcs before draining final buffered packets so no samples race teardown.
    if let Some(old_mic) = mic_opt.as_mut() {
        old_mic.stop_io();
    }
    if let Some(mut old_sys) = sys_opt.take() {
        old_sys.stop_io();
        let _ = sys_state.drain_consumer(
            &mut old_sys.consumer,
            false,
            &mut meter,
            bleed,
            &outputs.system_frames,
            &*outputs.on_warning,
        );
        drop(old_sys);
    }
    if let Some(mut old_mic) = mic_opt.take() {
        let _ = mic_state.drain_consumer(
            &mut old_mic.consumer,
            false,
            &mut meter,
            bleed,
            &outputs.mic_frames,
            &*outputs.on_warning,
        );
        drop(old_mic);
    }
    mic_state.flush_bleed(bleed, &outputs.mic_frames);

    // Pad both tracks to the same final frame so the finished recording matches meeting time.
    let stop_ns = current_host_time_ns();
    let stop_frame = mic_state.aligner.frame_for_host_time(stop_ns);
    let final_frame = stop_frame
        .max(mic_state.aligner.cursor_frames())
        .max(sys_state.aligner.cursor_frames());
    sys_state.pad_silence_to_frame(final_frame, 1, bleed, &outputs.system_frames);
    mic_state.pad_silence_to_frame(final_frame, 1, bleed, &outputs.mic_frames);

    let max_q = mic_state.rec_queue.len().max(sys_state.rec_queue.len());
    if mic_state.rec_queue.len() < max_q {
        mic_state.rec_queue.extend(std::iter::repeat_n(
            0.0f32,
            max_q - mic_state.rec_queue.len(),
        ));
    }
    if sys_state.rec_queue.len() < max_q {
        sys_state.rec_queue.extend(std::iter::repeat_n(
            0.0f32,
            max_q - sys_state.rec_queue.len(),
        ));
    }
    write_common_stereo(
        writer,
        &mut mic_state.rec_queue,
        &mut sys_state.rec_queue,
        &mut left_chunk,
        &mut right_chunk,
        &mut stereo_buf,
    )?;

    let final_ms = stop_ns.saturating_sub(t0_ns) as i64 / 1_000_000;
    elapsed_ms.store(final_ms, Ordering::Relaxed);

    loop_result
}

fn can_retry_rebuild(state: &TrackState) -> bool {
    match state.last_rebuild_attempt {
        None => true,
        Some(last) => last.elapsed() >= REBUILD_RETRY_INTERVAL,
    }
}

fn write_common_stereo(
    writer: &mut M4aWriter,
    left_q: &mut VecDeque<f32>,
    right_q: &mut VecDeque<f32>,
    left_chunk: &mut Vec<f32>,
    right_chunk: &mut Vec<f32>,
    stereo_buf: &mut Vec<f32>,
) -> AppResult<()> {
    let common = left_q.len().min(right_q.len());
    if common == 0 {
        return Ok(());
    }
    left_chunk.clear();
    right_chunk.clear();
    left_chunk.extend(left_q.drain(..common));
    right_chunk.extend(right_q.drain(..common));
    interleave_stereo(left_chunk, right_chunk, stereo_buf);
    writer.write_interleaved_stereo(stereo_buf)
}

// ------------------------------------------------------------- mic-only mode

struct MicOnlyOutputs {
    mic_frames: mpsc::Sender<AudioFrame>,
    on_level: Box<dyn Fn(LevelEvent) + Send>,
    on_warning: Box<dyn Fn(CaptureWarning) + Send>,
}

/// Duplicates a mono microphone chunk into balanced left and right channels.
fn mic_only_stereo(mono: &[f32], out: &mut Vec<f32>) {
    interleave_stereo(mono, mono, out);
}

fn write_mic_only_stereo(
    writer: &mut M4aWriter,
    mic_q: &mut VecDeque<f32>,
    mono_chunk: &mut Vec<f32>,
    stereo_buf: &mut Vec<f32>,
) -> AppResult<()> {
    if mic_q.is_empty() {
        return Ok(());
    }
    mono_chunk.clear();
    mono_chunk.extend(mic_q.drain(..));
    mic_only_stereo(mono_chunk, stereo_buf);
    writer.write_interleaved_stereo(stereo_buf)
}

/// Rebuilds the microphone on default-input changes, draining the old device first. Output device
/// changes are never observed here, so a mic-only capture never touches the system-audio tap.
#[allow(clippy::too_many_arguments)]
fn handle_mic_device_change(
    device_listener: &DefaultDeviceListener,
    mic_opt: &mut Option<MicSource>,
    mic_state: &mut TrackState,
    bleed: &mut BleedGate,
    meter: &mut LevelMeter,
    sender: &mpsc::Sender<AudioFrame>,
    on_warning: &(dyn Fn(CaptureWarning) + Send),
) {
    if device_listener.take_mic_changed() {
        mic_state.pending_rebuild = true;
        mic_state.rebuild_warned = false;
    }
    if !mic_state.pending_rebuild || !can_retry_rebuild(mic_state) {
        return;
    }
    mic_state.last_rebuild_attempt = Some(Instant::now());
    // Stop old IOProc, drain buffered samples, and destroy before opening new device.
    if let Some(mut old) = mic_opt.take() {
        old.stop_io();
        let _ = mic_state.drain_consumer(&mut old.consumer, true, meter, bleed, sender, on_warning);
    }
    mic_state.flush_bleed(bleed, sender);
    bleed.reset_echo_path();
    match MicSource::open() {
        Ok(new_mic) => {
            if let Err(err) = mic_state.on_device_rebuilt(new_mic.format.sample_rate) {
                on_warning(CaptureWarning {
                    track: Track::Me,
                    kind: CaptureWarningKind::DeviceChanged,
                    message: format!("Microphone changed, but converter failed: {err}"),
                });
            } else {
                *mic_opt = Some(new_mic);
                on_warning(CaptureWarning {
                    track: Track::Me,
                    kind: CaptureWarningKind::DeviceChanged,
                    message: "Switched to the new default microphone.".into(),
                });
            }
        }
        Err(err) => {
            if !mic_state.rebuild_warned {
                mic_state.rebuild_warned = true;
                on_warning(CaptureWarning {
                    track: Track::Me,
                    kind: CaptureWarningKind::DeviceChanged,
                    message: format!("Microphone changed; retrying capture: {err}"),
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_mic_only_worker(
    recording_path: PathBuf,
    t0_ns: u64,
    mut writer: M4aWriter,
    device_listener: DefaultDeviceListener,
    mic: MicSource,
    mut mic_state: TrackState,
    mut bleed: BleedGate,
    outputs: MicOnlyOutputs,
    stop_flag: Arc<AtomicBool>,
    elapsed_ms: Arc<AtomicI64>,
) -> AppResult<CaptureSummary> {
    let mut mic = Some(mic);
    let result = run_mic_only_inner(
        t0_ns,
        &mut writer,
        &device_listener,
        &mut mic,
        &mut mic_state,
        &mut bleed,
        &outputs,
        &stop_flag,
        &elapsed_ms,
    );

    // Tear down the Core Audio object before draining final buffers.
    drop(mic);
    drop(device_listener);

    let MicOnlyOutputs {
        mic_frames,
        on_level: _,
        on_warning: _,
    } = outputs;
    drop(mic_frames);

    let frames_written = match writer.finish() {
        Ok(frames) => frames,
        Err(finish_err) => {
            if let Err(work_err) = result {
                return Err(work_err);
            }
            return Err(finish_err);
        }
    };
    result?;

    let duration_ms =
        ((frames_written as f64) * 1000.0 / f64::from(RECORDING_SAMPLE_RATE_HZ)).round() as i64;
    Ok(CaptureSummary {
        duration_ms,
        recording_path,
    })
}

#[allow(clippy::too_many_arguments)]
fn run_mic_only_inner(
    t0_ns: u64,
    writer: &mut M4aWriter,
    device_listener: &DefaultDeviceListener,
    mic: &mut Option<MicSource>,
    mic_state: &mut TrackState,
    bleed: &mut BleedGate,
    outputs: &MicOnlyOutputs,
    stop_flag: &AtomicBool,
    elapsed_ms: &AtomicI64,
) -> AppResult<()> {
    let mut meter = LevelMeter::new(0);
    let mut mono_chunk = Vec::with_capacity(4_096);
    let mut stereo_buf = Vec::with_capacity(8_192);
    let min_lag_frames = (i64::from(RECORDING_SAMPLE_RATE_HZ) * TRACK_FLUSH_LAG_MS) / 1000;

    let mut mic_opt = mic.take();

    let loop_result = (|| -> AppResult<()> {
        while !stop_flag.load(Ordering::Acquire) {
            handle_mic_device_change(
                device_listener,
                &mut mic_opt,
                mic_state,
                bleed,
                &mut meter,
                &outputs.mic_frames,
                &*outputs.on_warning,
            );

            if let Some(src) = mic_opt.as_mut() {
                mic_state.drain_consumer(
                    &mut src.consumer,
                    true,
                    &mut meter,
                    bleed,
                    &outputs.mic_frames,
                    &*outputs.on_warning,
                )?;
            }

            let now_ns = current_host_time_ns();
            let now_ms = now_ns.saturating_sub(t0_ns) as i64 / 1_000_000;
            elapsed_ms.store(now_ms, Ordering::Relaxed);

            // Pad the quiet microphone timeline so the recording matches elapsed time.
            let now_frame = mic_state.aligner.frame_for_host_time(now_ns);
            let flush_target = now_frame.saturating_sub(min_lag_frames);
            mic_state.pad_silence_to_frame(
                flush_target,
                min_lag_frames,
                bleed,
                &outputs.mic_frames,
            );

            write_mic_only_stereo(
                writer,
                &mut mic_state.rec_queue,
                &mut mono_chunk,
                &mut stereo_buf,
            )?;

            if let Some(mut level) = meter.poll(now_ms) {
                level.system_peak = 0.0;
                (outputs.on_level)(level);
            }
            if let Some(warning) = mic_state.drops.poll(now_ms) {
                (outputs.on_warning)(warning);
            }

            thread::sleep(WORKER_TICK);
        }
        Ok(())
    })();

    // Stop the IOProc before draining final buffered packets so no samples race teardown.
    if let Some(old_mic) = mic_opt.as_mut() {
        old_mic.stop_io();
    }
    if let Some(mut old_mic) = mic_opt.take() {
        let _ = mic_state.drain_consumer(
            &mut old_mic.consumer,
            false,
            &mut meter,
            bleed,
            &outputs.mic_frames,
            &*outputs.on_warning,
        );
        drop(old_mic);
    }
    mic_state.flush_bleed(bleed, &outputs.mic_frames);

    let stop_ns = current_host_time_ns();
    let stop_frame = mic_state.aligner.frame_for_host_time(stop_ns);
    let final_frame = stop_frame.max(mic_state.aligner.cursor_frames());
    mic_state.pad_silence_to_frame(final_frame, 1, bleed, &outputs.mic_frames);
    write_mic_only_stereo(
        writer,
        &mut mic_state.rec_queue,
        &mut mono_chunk,
        &mut stereo_buf,
    )?;

    let final_ms = stop_ns.saturating_sub(t0_ns) as i64 / 1_000_000;
    elapsed_ms.store(final_ms, Ordering::Relaxed);

    loop_result
}

#[allow(clippy::too_many_arguments)]
fn run_mic_stream_worker(
    t0_ns: u64,
    device_listener: DefaultDeviceListener,
    mic: MicSource,
    mut mic_state: TrackState,
    mut bleed: BleedGate,
    mic_frames: mpsc::Sender<AudioFrame>,
    stop_flag: Arc<AtomicBool>,
    elapsed_ms: Arc<AtomicI64>,
) -> AppResult<()> {
    let mut mic = Some(mic);
    let result = run_mic_stream_inner(
        t0_ns,
        &device_listener,
        &mut mic,
        &mut mic_state,
        &mut bleed,
        &mic_frames,
        &stop_flag,
        &elapsed_ms,
    );
    drop(mic);
    drop(device_listener);
    drop(mic_frames);
    result
}

#[allow(clippy::too_many_arguments)]
fn run_mic_stream_inner(
    t0_ns: u64,
    device_listener: &DefaultDeviceListener,
    mic: &mut Option<MicSource>,
    mic_state: &mut TrackState,
    bleed: &mut BleedGate,
    mic_frames: &mpsc::Sender<AudioFrame>,
    stop_flag: &AtomicBool,
    elapsed_ms: &AtomicI64,
) -> AppResult<()> {
    let mut meter = LevelMeter::new(0);
    let ignore_warning = |_: CaptureWarning| {};
    let min_lag_frames = (i64::from(RECORDING_SAMPLE_RATE_HZ) * TRACK_FLUSH_LAG_MS) / 1000;
    let mut mic_opt = mic.take();

    let loop_result = (|| -> AppResult<()> {
        while !stop_flag.load(Ordering::Acquire) {
            handle_mic_device_change(
                device_listener,
                &mut mic_opt,
                mic_state,
                bleed,
                &mut meter,
                mic_frames,
                &ignore_warning,
            );
            if let Some(src) = mic_opt.as_mut() {
                mic_state.drain_consumer(
                    &mut src.consumer,
                    true,
                    &mut meter,
                    bleed,
                    mic_frames,
                    &ignore_warning,
                )?;
            }

            let now_ns = current_host_time_ns();
            let now_ms = now_ns.saturating_sub(t0_ns) as i64 / 1_000_000;
            elapsed_ms.store(now_ms, Ordering::Relaxed);

            let now_frame = mic_state.aligner.frame_for_host_time(now_ns);
            let flush_target = now_frame.saturating_sub(min_lag_frames);
            mic_state.pad_silence_to_frame(flush_target, min_lag_frames, bleed, mic_frames);
            // Dictation has no file timeline: discard the meeting-format recording queue.
            mic_state.rec_queue.clear();

            thread::sleep(WORKER_TICK);
        }
        Ok(())
    })();

    if let Some(old_mic) = mic_opt.as_mut() {
        old_mic.stop_io();
    }
    if let Some(mut old_mic) = mic_opt.take() {
        let _ = mic_state.drain_consumer(
            &mut old_mic.consumer,
            false,
            &mut meter,
            bleed,
            mic_frames,
            &ignore_warning,
        );
        drop(old_mic);
    }
    mic_state.flush_bleed(bleed, mic_frames);
    mic_state.rec_queue.clear();

    loop_result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires live audio devices and granted macOS microphone/system-audio permissions"]
    fn live_capture_smoke_test() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("live-smoke.m4a");
        let (mic_tx, _mic_rx) = mpsc::channel(128);
        let (sys_tx, _sys_rx) = mpsc::channel(128);
        let capture = Capture::start(
            CaptureConfig {
                recording_path: path.clone(),
                echo_suppression: Arc::new(AtomicBool::new(false)),
                mode: crate::contracts::CaptureMode::Meeting,
            },
            CaptureOutputs {
                mic_frames: mic_tx,
                system_frames: sys_tx,
                on_level: Box::new(|_| {}),
                on_warning: Box::new(|_| {}),
            },
        )
        .unwrap();
        thread::sleep(Duration::from_secs(2));
        let summary = capture.stop().unwrap();
        assert!(summary.duration_ms >= 1_500);
        assert!(path.exists());
    }

    #[test]
    #[ignore = "may trigger macOS permission prompts on first run"]
    fn permissions_prompt_smoke_test() {
        let report = permissions();
        assert!(matches!(
            report.microphone,
            crate::contracts::PermissionState::Granted
                | crate::contracts::PermissionState::Denied
                | crate::contracts::PermissionState::NotDetermined
                | crate::contracts::PermissionState::Unknown
        ));
    }

    #[test]
    fn mic_only_never_selects_the_system_tap_path() {
        assert!(!uses_system_tap(CaptureMode::MicOnly));
        assert!(uses_system_tap(CaptureMode::Meeting));
        assert_eq!(CaptureMode::default(), CaptureMode::Meeting);
    }

    #[test]
    fn mic_only_stereo_duplicates_mono_to_both_channels() {
        let mono = [0.5_f32, -0.25, 0.0, 0.125];
        let mut stereo = Vec::new();
        mic_only_stereo(&mono, &mut stereo);
        assert_eq!(stereo, vec![0.5, 0.5, -0.25, -0.25, 0.0, 0.0, 0.125, 0.125]);
        assert!(
            stereo
                .as_chunks::<2>()
                .0
                .iter()
                .all(|frame| frame[0] == frame[1]),
            "left and right channels must carry the same mono microphone sample"
        );
    }

    #[test]
    fn interleave_stereo_called_with_mono_for_balanced_playback() {
        let mono = [0.1_f32, 0.2, 0.3];
        let mut stereo = Vec::new();
        interleave_stereo(&mono, &mono, &mut stereo);
        assert_eq!(stereo, vec![0.1, 0.1, 0.2, 0.2, 0.3, 0.3]);
    }
}
