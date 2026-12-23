//! How much a call may send or receive per second.
use std::time::Instant;

pub(super) struct Budget {
    capacity: f64,
    per_second: f64,
    tokens: f64,
    last: Instant,
}

impl Budget {
    pub(super) fn new(capacity: f64, per_second: f64) -> Self {
        Self { capacity, per_second, tokens: capacity, last: Instant::now() }
    }

    pub(super) fn consume(&mut self, cost: f64) -> bool {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.tokens = (self.tokens + elapsed * self.per_second).min(self.capacity);
        self.last = now;
        self.tokens -= cost;
        self.tokens >= 0.0
    }
}
