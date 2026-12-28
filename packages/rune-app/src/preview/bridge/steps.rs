use super::HistoryAction;
use std::{cell::Cell, collections::VecDeque};

// All preview frames in this Web window share one browser history. A step
// survives the removal of its frame, even when it replaced a forward branch
// without changing history.length.
std::thread_local! {
    static JOINT_STEP: Cell<u64> = const { Cell::new(0) };
}

#[derive(Default)]
pub(crate) struct FrameSteps {
    last_step: u64,
    keys: VecDeque<String>,
    loaded: bool,
    pub(crate) ready: bool,
}

impl FrameSteps {
    pub(crate) fn interrupt() {
        JOINT_STEP.set(JOINT_STEP.get().wrapping_add(1));
    }

    fn observe(&mut self, moved: bool) {
        if self.last_step != JOINT_STEP.get() {
            self.keys.clear();
        }
        if moved {
            Self::interrupt();
        }
        self.last_step = JOINT_STEP.get();
    }

    // An SVG or a document without scripts can navigate before the first
    // location message. The iframe still reports the document changes.
    pub(crate) fn loaded(&mut self) {
        if self.loaded {
            self.observe(true);
        }
        self.loaded = true;
    }

    pub(crate) fn record(&mut self, key: &str, action: HistoryAction) {
        let initial = self.keys.is_empty() && action == HistoryAction::Load;
        self.observe(!initial && action != HistoryAction::Replace);
        if !self.can_step(key) {
            if self.keys.len() == 128 {
                self.keys.pop_front();
            }
            self.keys.push_back(key.to_owned());
        }
    }

    pub(crate) fn can_step(&self, key: &str) -> bool {
        self.last_step == JOINT_STEP.get() && self.keys.iter().any(|entry| entry == key)
    }
}

#[test]
fn closing_a_frame_does_not_undo_its_visit_in_the_browser() {
    use HistoryAction::{Load, Replace, Visit};
    let mut first = FrameSteps::default();
    first.record("form", Load);
    first.record("details", Visit);
    let mut other = FrameSteps::default();
    other.record("note", Load);
    other.record("note", Replace);
    assert!(first.can_step("form"));
    other.record("next", Visit);
    drop(other);
    assert!(!first.can_step("form"));
    first.record("details", Replace);
    assert!(!first.can_step("form"));
    first.record("more", Visit);
    assert!(first.can_step("details"));

    let mut image = FrameSteps::default();
    image.loaded();
    assert!(first.can_step("details"));
    image.record("linked-page", Load);
    image.loaded();
    assert!(!first.can_step("details"));
}
