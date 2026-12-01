use super::{ClearOutcome, RestoreMode, Result, Store, windows::RestorePolicy};

impl Store {
    pub(crate) fn needs_profile_policy(&self, policy: &RestorePolicy) -> bool {
        self.files.restore_profile.is_some()
            && (!self.files.accepts_policy(policy)
                || self
                    .gate
                    .lock()
                    .is_ok_and(|gate| (gate.restore == RestoreMode::Enabled) != policy.enabled))
    }

    pub(crate) async fn apply_profile_policy(&self, policy: RestorePolicy) -> Result<ClearOutcome> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let outcome = Self::remove_startup_files(
                &store.files,
                None,
                &store.state_lock,
                &store.file_drafts_lock,
                &store.staged,
                &store.file_drafts_queue,
                false,
            );
            let enabled = outcome.all_ok() && policy.enabled;
            if outcome.all_ok() {
                store.files.accept_policy(policy)?;
            }
            let mut gate = store.gate.lock().map_err(|_| "state store unavailable")?;
            gate.restore = if enabled {
                RestoreMode::Enabled
            } else {
                RestoreMode::Disabled
            };
            gate.frozen = false;
            Ok(outcome)
        })
        .await?
    }
}
