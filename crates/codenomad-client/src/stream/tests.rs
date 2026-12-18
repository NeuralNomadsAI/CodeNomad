use super::*;

mod admission;
mod dispatch_and_placement;
mod hanging_and_probes;
mod quota_and_frames;
mod staleness_watchdog;

#[derive(Clone)]
struct FakeClock {
    now: Arc<std::sync::Mutex<staleness::Stamp>>,
}

impl FakeClock {
    fn new(wall_ms: u64) -> Self {
        Self {
            now: Arc::new(std::sync::Mutex::new(staleness::Stamp {
                monotonic: runtime::Instant::now(),
                wall_ms,
            })),
        }
    }

    fn advance_monotonic(&self, delta: Duration) {
        self.now.lock().unwrap().monotonic += delta;
    }

    fn advance_wall_ms(&self, delta_ms: u64) {
        let mut guard = self.now.lock().unwrap();
        guard.wall_ms = guard.wall_ms.saturating_add(delta_ms);
    }

    fn rewind_wall_ms(&self, delta_ms: u64) {
        let mut guard = self.now.lock().unwrap();
        guard.wall_ms = guard.wall_ms.saturating_sub(delta_ms);
    }
}

impl staleness::Clock for FakeClock {
    fn now(&self) -> staleness::Stamp {
        *self.now.lock().unwrap()
    }
}
