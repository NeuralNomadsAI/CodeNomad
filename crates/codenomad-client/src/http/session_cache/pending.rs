use crate::http::Http;

#[derive(Clone, Default)]
pub(crate) struct PendingScanState {
    pub(crate) cursor: usize,
    pub(crate) pending_splits: Vec<Vec<String>>,
    pub(crate) max_batch_size: Option<usize>,
}

impl Http {
    pub fn record_workspace_name(&self, workspace_id: &str, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let mut names = self.6.workspace_names.lock().unwrap();
        if names.len() >= 256 && !names.contains_key(workspace_id) {
            return;
        }
        names.insert(workspace_id.to_owned(), trimmed.to_owned());
    }

    pub fn workspace_name(&self, workspace_id: &str) -> Option<String> {
        self.6
            .workspace_names
            .lock()
            .unwrap()
            .get(workspace_id)
            .cloned()
    }
    pub(crate) fn pending_scan_cursor(&self, workspace_id: &str) -> usize {
        self.pending_scan_state(workspace_id).cursor
    }
    pub(crate) fn set_pending_scan_cursor(&self, workspace_id: &str, cursor: usize) {
        let mut state = self.pending_scan_state(workspace_id);
        state.cursor = cursor;
        if cursor == 0 {
            state.pending_splits.clear();
            state.max_batch_size = None;
        }
        self.set_pending_scan_state(workspace_id, state);
    }
    pub(crate) fn clear_pending_splits(&self, workspace_id: &str) {
        let mut states = self.6.pending_scan_states.lock().unwrap();
        if let Some(state) = states.get_mut(workspace_id) {
            state.pending_splits.clear();
            state.max_batch_size = None;
            if state.cursor == 0 {
                states.remove(workspace_id);
            }
        }
    }
    pub(crate) fn pending_scan_state(&self, workspace_id: &str) -> PendingScanState {
        self.6
            .pending_scan_states
            .lock()
            .unwrap()
            .get(workspace_id)
            .cloned()
            .unwrap_or_default()
    }
    pub(crate) fn set_pending_scan_state(&self, workspace_id: &str, mut state: PendingScanState) {
        let mut states = self.6.pending_scan_states.lock().unwrap();
        if state.cursor == 0 && state.pending_splits.is_empty() && state.max_batch_size.is_none() {
            states.remove(workspace_id);
            return;
        }
        const MAX_PENDING_SPLIT_DIRS: usize = 4096;
        let mut kept_dirs = 0usize;
        state.pending_splits.retain(|batch| {
            if batch.is_empty() || kept_dirs >= MAX_PENDING_SPLIT_DIRS {
                return false;
            }
            kept_dirs += batch.len();
            true
        });
        if states.len() >= 256 && !states.contains_key(workspace_id) {
            states.clear();
        }
        states.insert(workspace_id.to_owned(), state);
    }
}
