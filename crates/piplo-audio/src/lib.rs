//! Bounded live microphone data, never written to disk.

use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
pub mod macos;

pub const SPEECH_RATE: u32 = 16_000;
pub const RING_FRAMES: usize = 96_000;

#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub value: f32,
    pub at: Instant,
    pub sequence: u64,
    pub rate: u32,
}

pub struct Input {
    inner: Producer<Frame>,
    overflow: Arc<AtomicU64>,
    sequence: u64,
}

pub struct Drain {
    inner: Consumer<Frame>,
    overflow: Arc<AtomicU64>,
}

pub fn channel(capacity: usize) -> (Input, Drain) {
    let (producer, consumer) = RingBuffer::new(capacity.clamp(1, RING_FRAMES));
    let overflow = Arc::new(AtomicU64::new(0));
    (
        Input {
            inner: producer,
            overflow: overflow.clone(),
            sequence: 0,
        },
        Drain {
            inner: consumer,
            overflow,
        },
    )
}

impl Input {
    pub fn write<T: Copy>(
        &mut self,
        data: &[T],
        channels: usize,
        rate: u32,
        first: Instant,
        convert: impl Fn(T) -> f32,
    ) {
        if channels == 0 || !(8_000..=384_000).contains(&rate) {
            return;
        }
        let mut lost = 0;
        for (i, interleaved) in data.chunks_exact(channels).enumerate() {
            let value = interleaved.iter().copied().map(&convert).sum::<f32>() / channels as f32;
            let at = first + offset(i as u64, rate);
            let sample = Frame {
                value: if value.is_finite() {
                    value.clamp(-1., 1.)
                } else {
                    0.
                },
                at,
                sequence: self.sequence,
                rate,
            };
            self.sequence = self.sequence.wrapping_add(1);
            if self.inner.push(sample).is_err() {
                lost += 1;
            }
        }
        self.overflow.fetch_add(lost, Ordering::Relaxed);
    }
}

fn offset(index: u64, rate: u32) -> Duration {
    Duration::from_nanos(index.saturating_mul(1_000_000_000) / u64::from(rate))
}

impl Drain {
    pub fn next_frame(&mut self) -> Option<Frame> {
        self.inner.pop().ok()
    }

    pub fn overflowed(&self) -> u64 {
        self.overflow.load(Ordering::Relaxed)
    }

    pub fn clear(&mut self) {
        for _ in 0..RING_FRAMES {
            if self.next_frame().is_none() {
                break;
            }
        }
    }
}

pub struct Resampler {
    rate: u32,
    previous: Option<Frame>,
    origin: Option<Instant>,
    emitted: u64,
}

impl Default for Resampler {
    fn default() -> Self {
        Self::at_rate(SPEECH_RATE)
    }
}

impl Resampler {
    pub fn at_rate(rate: u32) -> Self {
        assert!((8_000..=48_000).contains(&rate));
        Self {
            rate,
            previous: None,
            origin: None,
            emitted: 0,
        }
    }

    /// Returns false on an input discontinuity; callers must end the current utterance.
    pub fn push(&mut self, frame: Frame, mut output: impl FnMut(f32, Instant)) -> bool {
        let Some(previous) = self.previous else {
            self.origin = Some(frame.at);
            self.previous = Some(frame);
            self.emitted = 1;
            output(frame.value, frame.at);
            return true;
        };
        let expected = offset(1, frame.rate);
        let elapsed = frame.at.checked_duration_since(previous.at);
        if previous.rate != frame.rate
            || previous.sequence.wrapping_add(1) != frame.sequence
            || elapsed.is_none_or(|delta| delta > expected * 4 || delta.is_zero())
        {
            *self = Self::at_rate(self.rate);
            return false;
        }
        let origin = self.origin.unwrap_or(previous.at);
        for _ in 0..16 {
            let next = origin + offset(self.emitted, self.rate);
            if next > frame.at {
                break;
            }
            let span = (frame.at - previous.at).as_secs_f32();
            let fraction = next.saturating_duration_since(previous.at).as_secs_f32() / span;
            output(
                previous.value + (frame.value - previous.value) * fraction,
                next,
            );
            self.emitted += 1;
        }
        self.previous = Some(frame);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_48khz_capture_to_moonshine_and_realtime_rates() {
        let start = Instant::now();
        for target in [16_000, 24_000] {
            let (mut input, mut drain) = channel(48_001);
            input.write(&vec![0.25; 48_001], 1, 48_000, start, |value| value);
            let mut resampler = Resampler::at_rate(target);
            let mut count = 0;
            while let Some(frame) = drain.next_frame() {
                assert!(resampler.push(frame, |value, at| {
                    assert_eq!(value, 0.25);
                    assert_eq!(at, start + offset(count, target));
                    count += 1;
                }));
            }
            assert_eq!(count, u64::from(target) + 1);
        }
    }
}

#[derive(Default)]
pub struct Waveform {
    bins: [f32; 24],
    index: usize,
    count: usize,
}

impl Waveform {
    pub fn push(&mut self, sample: f32) {
        self.bins[self.index] = self.bins[self.index].max(sample.abs());
        self.count += 1;
        if self.count == SPEECH_RATE as usize / 40 {
            self.index = (self.index + 1) % self.bins.len();
            self.bins[self.index] = 0.;
            self.count = 0;
        }
    }

    pub fn values(&self) -> [f32; 24] {
        std::array::from_fn(|index| self.bins[(self.index + 1 + index) % self.bins.len()])
    }
}
