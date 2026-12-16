use std::collections::VecDeque;
use std::time::Instant;

const SAMPLE_LIMIT: usize = 120;

#[derive(Default)]
pub(crate) struct Metrics {
    input: Option<Instant>,
    feedback: VecDeque<f64>,
    frames: VecDeque<(f64, u32)>,
    previous_frame: Option<(f64, f64)>,
}

impl Metrics {
    pub(crate) fn begin(&mut self, input: Instant) {
        self.previous_frame = None;
        self.input = Some(input);
    }

    pub(crate) fn end(&mut self) {
        self.input = None;
        self.previous_frame = None;
    }

    pub(crate) fn frame(&mut self, timestamp: f64, target: f64, sampled: Instant) {
        if let Some(input) = self.input.take() {
            let elapsed = sampled.saturating_duration_since(input).as_secs_f64() * 1_000.0;
            push(&mut self.feedback, elapsed);
        }
        let period = target - timestamp;
        if !timestamp.is_finite() || !period.is_finite() || period <= 0.0 {
            self.previous_frame = None;
            return;
        }
        if let Some((previous, expected)) = self.previous_frame {
            let interval = timestamp - previous;
            if interval > 0.0 && interval.is_finite() {
                // Use the prior callback's target; the current period may already have changed.
                let missed = ((interval / expected).round() as u32).saturating_sub(1);
                push(&mut self.frames, (interval * 1_000.0, missed));
            }
        }
        self.previous_frame = Some((timestamp, period));
    }

    pub(crate) fn describe(&self) -> [String; 2] {
        let latency = percentile(self.feedback.iter().copied()).map_or_else(
            || "First frame callback: no samples".to_owned(),
            |p95| {
                format!(
                    "Input → first frame callback p95: {p95:.1} ms (n={})",
                    self.feedback.len()
                )
            },
        );
        let frames = percentile(self.frames.iter().map(|(interval, _)| *interval)).map_or_else(
            || "Frame intervals: no samples".to_owned(),
            |p95| {
                let missed = self
                    .frames
                    .iter()
                    .map(|(_, missed)| u64::from(*missed))
                    .sum::<u64>();
                let count = self.frames.len() as u64;
                let percent = 100.0 * missed as f64 / (count + missed) as f64;
                format!("Frame interval p95: {p95:.1} ms · {percent:.1}% gaps (n={count})")
            },
        );
        [latency, frames]
    }
}

fn push<T>(samples: &mut VecDeque<T>, sample: T) {
    if samples.len() == SAMPLE_LIMIT {
        samples.pop_front();
    }
    samples.push_back(sample);
}

fn percentile(samples: impl Iterator<Item = f64>) -> Option<f64> {
    let mut sorted: Vec<_> = samples.collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_unstable_by(f64::total_cmp);
    Some(sorted[(sorted.len() * 95).div_ceil(100) - 1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn uses_the_display_links_reported_period_and_bounds_history() {
        let mut metrics = Metrics::default();
        let input = Instant::now();
        metrics.begin(input);
        let callback = input + Duration::from_millis(12);
        metrics.frame(1.0, 1.01, callback);
        metrics.frame(1.02, 1.03, callback);
        assert_eq!(metrics.feedback.len(), 1);
        assert!(metrics.describe()[0].contains("12.0 ms"));
        assert!(metrics.describe()[1].contains("50.0% gaps"));
        for index in 3..150 {
            metrics.frame(
                1.0 + f64::from(index) * 0.01,
                1.01 + f64::from(index) * 0.01,
                callback,
            );
        }
        assert_eq!(metrics.frames.len(), SAMPLE_LIMIT);
        metrics.end();
        metrics.frame(5.0, 5.01, callback);
        assert_eq!(metrics.frames.back().unwrap().1, 0);
    }
}
