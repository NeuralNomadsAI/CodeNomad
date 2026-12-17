use std::{
    collections::{HashSet, VecDeque},
    rc::{Rc, Weak},
};

use codenomad_client::live_voice::LiveVoiceEngine;

use crate::State;

const MAX_INTERRUPTED_RESPONSES: usize = 256;

#[derive(Default)]
pub(super) struct InterruptedResponses {
    set: HashSet<String>,
    order: VecDeque<String>,
}

impl InterruptedResponses {
    pub(super) fn insert(&mut self, id: String) {
        if self.set.insert(id.clone()) {
            self.order.push_back(id);
            while self.order.len() > MAX_INTERRUPTED_RESPONSES {
                if let Some(evicted) = self.order.pop_front() {
                    self.set.remove(&evicted);
                }
            }
        }
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.set.contains(id)
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.set.len()
    }
}

#[derive(Clone)]
pub(super) struct OpenContext {
    pub(super) occurrence: Rc<()>,
    scope: Weak<()>,
    binding_scope: Weak<()>,
    pub(super) origin: Option<String>,
    pub(super) session_key: Option<(String, String)>,
    pub(super) engine: LiveVoiceEngine,
}

impl OpenContext {
    pub(super) fn capture(s: &State, engine: LiveVoiceEngine) -> Self {
        Self {
            occurrence: Rc::new(()),
            scope: Rc::downgrade(&s.input_scope),
            binding_scope: Rc::downgrade(&s.composer.picker.binding_scope()),
            origin: super::availability::backend_origin(s),
            session_key: s
                .composer
                .picker
                .backend()
                .map(|b| (b.workspace.clone(), b.session.clone())),
            engine,
        }
    }

    pub(super) fn matches(&self, s: &State) -> bool {
        let current_scope = Rc::downgrade(&s.input_scope);
        let current_binding = Rc::downgrade(&s.composer.picker.binding_scope());
        let current_origin = super::availability::backend_origin(s);
        let current_session = s
            .composer
            .picker
            .backend()
            .map(|b| (b.workspace.clone(), b.session.clone()));
        !s.screen.is_launcher()
            && self.scope.ptr_eq(&current_scope)
            && self.binding_scope.ptr_eq(&current_binding)
            && current_origin == self.origin
            && current_session == self.session_key
            && (!s.composer.live_voice.engine_loaded
                || LiveVoiceEngine::from_conversation(s.composer.live_voice.engine)
                    == Some(self.engine))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_responses_is_capped_with_fifo_eviction() {
        let mut interrupted = InterruptedResponses::default();
        for i in 0..MAX_INTERRUPTED_RESPONSES {
            interrupted.insert(format!("resp-{i}"));
        }
        assert_eq!(interrupted.len(), MAX_INTERRUPTED_RESPONSES);

        // Re-inserting an already-tracked response id does not evict anything.
        interrupted.insert("resp-0".into());
        assert_eq!(interrupted.len(), MAX_INTERRUPTED_RESPONSES);
        assert!(interrupted.contains("resp-0"));

        // Inserting beyond 256 evicts the oldest entries in FIFO order.
        interrupted.insert("resp-new-1".into());
        interrupted.insert("resp-new-2".into());
        assert_eq!(interrupted.len(), MAX_INTERRUPTED_RESPONSES);
        assert!(!interrupted.contains("resp-0"));
        assert!(!interrupted.contains("resp-1"));
        assert!(interrupted.contains("resp-2"));
        assert!(interrupted.contains("resp-new-1"));
        assert!(interrupted.contains("resp-new-2"));
    }
}
