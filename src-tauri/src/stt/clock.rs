//! Maps Deepgram stream time (audio actually sent) back to meeting time.

use std::collections::VecDeque;

use crate::contracts::STT_SAMPLE_RATE_HZ;

/// Hard upper bound on retained spans so memory stays constant even if a server
/// never sends a final result.
const MAX_SPANS: usize = 4_096;

/// Tolerance when coalescing contiguous frames whose `start_ms` rounded by ±1 ms.
const COALESCE_TOLERANCE_MS: i64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct TimeSpan {
    /// Sample offset within the current Deepgram connection (starts at 0).
    stream_start: u64,
    stream_end: u64,
    /// Meeting time in milliseconds corresponding to `stream_start`.
    meeting_start_ms: i64,
}

impl TimeSpan {
    fn meeting_ms_at(&self, stream_sample: u64, sample_rate_hz: u64) -> i64 {
        let delta_samples = stream_sample as i128 - self.stream_start as i128;
        let delta_ms = (delta_samples * 1_000) / sample_rate_hz as i128;
        (self.meeting_start_ms as i128 + delta_ms).max(0) as i64
    }

    fn meeting_end_ms(&self, sample_rate_hz: u64) -> i64 {
        self.meeting_ms_at(self.stream_end, sample_rate_hz)
    }
}

/// Tracks the mapping between Deepgram's gap-free stream clock and meeting time.
#[derive(Debug)]
pub(crate) struct StreamClock {
    sample_rate_hz: u64,
    total_stream_samples: u64,
    spans: VecDeque<TimeSpan>,
    /// Meeting time of the end of the last pruned span, used as a floor if a
    /// response references a sample slightly before the first retained span.
    last_pruned_ms: Option<i64>,
    max_spans: usize,
}

impl Default for StreamClock {
    fn default() -> Self {
        Self::new(STT_SAMPLE_RATE_HZ, MAX_SPANS)
    }
}

impl StreamClock {
    pub(crate) fn new(sample_rate_hz: u32, max_spans: usize) -> Self {
        Self {
            sample_rate_hz: u64::from(sample_rate_hz.max(1)),
            total_stream_samples: 0,
            spans: VecDeque::new(),
            last_pruned_ms: None,
            max_spans: max_spans.max(1),
        }
    }

    /// Records a frame sent on the active WebSocket connection. Empty frames are ignored.
    pub(crate) fn record_frame(&mut self, meeting_start_ms: i64, sample_count: usize) {
        if sample_count == 0 {
            return;
        }
        let start = self.total_stream_samples;
        let end = start.saturating_add(sample_count as u64);
        self.total_stream_samples = end;

        if let Some(last) = self.spans.back_mut() {
            let expected_ms = last.meeting_end_ms(self.sample_rate_hz);
            if meeting_start_ms >= expected_ms.saturating_sub(COALESCE_TOLERANCE_MS)
                && meeting_start_ms <= expected_ms.saturating_add(COALESCE_TOLERANCE_MS)
            {
                last.stream_end = end;
                return;
            }
        }

        if self.spans.len() >= self.max_spans
            && let Some(evicted) = self.spans.pop_front()
        {
            self.last_pruned_ms = Some(evicted.meeting_end_ms(self.sample_rate_hz));
        }
        self.spans.push_back(TimeSpan {
            stream_start: start,
            stream_end: end,
            meeting_start_ms: meeting_start_ms.max(0),
        });
    }

    /// Resets stream position after a reconnect. Deepgram restarts stream time at 0
    /// on each new socket.
    pub(crate) fn reset(&mut self) {
        self.total_stream_samples = 0;
        self.spans.clear();
        self.last_pruned_ms = None;
    }

    /// Converts a word/segment start timestamp (seconds in stream time) to meeting ms.
    /// At an exact gap boundary, prefers the later span (where the next audio starts).
    pub(crate) fn map_start_sec(&self, stream_sec: f64) -> i64 {
        let sample = self.sec_to_samples(stream_sec);
        self.map_sample(sample, true)
    }

    /// Converts a word/segment end timestamp (seconds in stream time) to meeting ms.
    /// At an exact gap boundary, prefers the earlier span (where the previous audio ended).
    pub(crate) fn map_end_sec(&self, stream_sec: f64) -> i64 {
        let sample = self.sec_to_samples(stream_sec);
        self.map_sample(sample, false)
    }

    /// Drops spans strictly before `stream_sec` once a final result passes them.
    pub(crate) fn prune_before_sec(&mut self, stream_sec: f64) {
        let cutoff = self.sec_to_samples(stream_sec);
        while let Some(front) = self.spans.front().copied() {
            if front.stream_end <= cutoff {
                self.last_pruned_ms = Some(front.meeting_end_ms(self.sample_rate_hz));
                self.spans.pop_front();
            } else if front.stream_start < cutoff {
                let new_meeting_ms = front.meeting_ms_at(cutoff, self.sample_rate_hz);
                if let Some(front_mut) = self.spans.front_mut() {
                    front_mut.stream_start = cutoff;
                    front_mut.meeting_start_ms = new_meeting_ms;
                }
                self.last_pruned_ms = Some(new_meeting_ms);
                break;
            } else {
                break;
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn span_count(&self) -> usize {
        self.spans.len()
    }

    fn sec_to_samples(&self, stream_sec: f64) -> u64 {
        if !stream_sec.is_finite() || stream_sec <= 0.0 {
            return 0;
        }
        let samples = (stream_sec * self.sample_rate_hz as f64).round();
        if samples >= u64::MAX as f64 {
            u64::MAX
        } else {
            samples as u64
        }
    }

    fn map_sample(&self, sample: u64, prefer_later: bool) -> i64 {
        let Some(first) = self.spans.front() else {
            if let Some(pruned_ms) = self.last_pruned_ms {
                return pruned_ms;
            }
            return ((sample as i128 * 1_000) / self.sample_rate_hz as i128) as i64;
        };

        if sample < first.stream_start {
            return self.last_pruned_ms.unwrap_or(first.meeting_start_ms);
        }

        for span in &self.spans {
            if prefer_later {
                if sample >= span.stream_start && sample < span.stream_end {
                    return span.meeting_ms_at(sample, self.sample_rate_hz);
                }
            } else if sample > span.stream_start && sample <= span.stream_end {
                return span.meeting_ms_at(sample, self.sample_rate_hz);
            }
        }

        // Exact match at sample == first.stream_start when prefer_later is false.
        if sample == first.stream_start {
            return first.meeting_start_ms;
        }

        if let Some(last) = self.spans.back() {
            return last.meeting_ms_at(sample, self.sample_rate_hz);
        }
        first.meeting_start_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_across_multiple_gaps_and_boundary() {
        let mut clock = StreamClock::default();
        // Frame 1: 0..1000 ms (16_000 samples)
        clock.record_frame(0, 16_000);
        // Contiguous frame 2: 1000..2000 ms (coalesced)
        clock.record_frame(1_000, 16_000);
        assert_eq!(clock.span_count(), 1);

        // 4 s silent gap -> Frame 3: meeting 6000..7000 ms (stream 2.0..3.0 s)
        clock.record_frame(6_000, 16_000);
        // 10 s silent gap -> Frame 4: meeting 17000..18000 ms (stream 3.0..4.0 s)
        clock.record_frame(17_000, 16_000);
        assert_eq!(clock.span_count(), 3);

        assert_eq!(clock.map_start_sec(0.5), 500);
        assert_eq!(clock.map_end_sec(2.0), 2_000);
        assert_eq!(clock.map_start_sec(2.0), 6_000);
        assert_eq!(clock.map_end_sec(2.75), 6_750);
        assert_eq!(clock.map_end_sec(3.0), 7_000);
        assert_eq!(clock.map_start_sec(3.0), 17_000);
        assert_eq!(clock.map_end_sec(3.5), 17_500);
    }

    #[test]
    fn prune_and_max_spans_keep_memory_bounded() {
        let mut clock = StreamClock::new(STT_SAMPLE_RATE_HZ, 8);
        for i in 0..500 {
            clock.record_frame(i * 10_000, 16_000);
            assert!(clock.span_count() <= 8);
        }

        let mut pruned = StreamClock::default();
        for i in 0..100 {
            pruned.record_frame(i * 5_000, 16_000);
        }
        assert_eq!(pruned.span_count(), 100);
        pruned.prune_before_sec(98.5);
        assert_eq!(pruned.span_count(), 2);
        assert_eq!(pruned.map_start_sec(98.5), 98 * 5_000 + 500);
        assert_eq!(pruned.map_start_sec(99.2), 99 * 5_000 + 200);
    }

    #[test]
    fn reset_restarts_stream_time_at_zero() {
        let mut clock = StreamClock::default();
        clock.record_frame(0, 16_000);
        clock.record_frame(5_000, 16_000);
        assert_eq!(clock.map_start_sec(1.5), 5_500);

        clock.reset();
        assert_eq!(clock.span_count(), 0);
        clock.record_frame(42_000, 16_000);
        assert_eq!(clock.map_start_sec(0.25), 42_250);
    }
}
