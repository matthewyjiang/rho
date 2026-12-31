use std::time::Duration;

const MIN_GENERATION_OUTPUT_TOKENS: u64 = 32;
const MIN_GENERATION_TIME: Duration = Duration::from_millis(500);

/// The token-weighted average rate at which a run's model calls generated.
#[derive(Default)]
pub(super) struct GenerationRate {
    output_tokens: u64,
    time: Duration,
}

impl GenerationRate {
    /// Counts a call that generated at least 32 tokens over at least 500ms;
    /// a smaller one says little about the rate.
    pub(super) fn record(&mut self, output_tokens: u64, time: Duration) {
        if output_tokens < MIN_GENERATION_OUTPUT_TOKENS || time < MIN_GENERATION_TIME {
            return;
        }
        self.output_tokens = self.output_tokens.saturating_add(output_tokens);
        self.time = self.time.saturating_add(time);
    }

    /// Whole tokens per second; `None` before a call counted.
    pub(super) fn tokens_per_second(&self) -> Option<u64> {
        (!self.time.is_zero())
            .then(|| (self.output_tokens as f64 / self.time.as_secs_f64()).round() as u64)
    }
}
