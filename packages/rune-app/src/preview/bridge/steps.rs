use std::{cell::Cell, collections::VecDeque};

// All frames in this Web window share a browser history. A removed frame
// can leave steps even when its own document never navigated: a nested
// frame can visit a page without reporting it to us or changing history.length.
std::thread_local! {
    static CLOSED_FRAMES: Cell<u64> = const { Cell::new(0) };
}

#[derive(Default)]
pub(crate) struct FrameSteps {
    since: u64,
    keys: VecDeque<String>,
}

impl FrameSteps {
    pub(crate) fn frame_closed() {
        CLOSED_FRAMES.set(CLOSED_FRAMES.get().wrapping_add(1));
    }

    pub(crate) fn record(&mut self, key: &str) {
        if self.since != CLOSED_FRAMES.get() {
            self.keys.clear();
            self.since = CLOSED_FRAMES.get();
        }
        if !self.can_step(key) {
            if self.keys.len() == 128 {
                self.keys.pop_front();
            }
            self.keys.push_back(key.to_owned());
        }
    }

    pub(crate) fn can_step(&self, key: &str) -> bool {
        self.since == CLOSED_FRAMES.get() && self.keys.iter().any(|entry| entry == key)
    }
}

#[test]
fn browser_steps_resume_only_between_entries_observed_after_a_sibling_closed() {
    let mut first = FrameSteps::default();
    first.record("form");
    first.record("details");
    assert!(first.can_step("form"));
    FrameSteps::frame_closed();
    assert!(!first.can_step("form"));
    first.record("details");
    assert!(!first.can_step("form"));
    first.record("more");
    assert!(first.can_step("details"));
}
