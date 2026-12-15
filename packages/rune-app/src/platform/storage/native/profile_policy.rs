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

    // None means the unreadable preference recovered: reload this generation in place.
    pub(crate) async fn apply_profile_policy(
        &self,
        policy: RestorePolicy,
    ) -> Result<Option<ClearOutcome>> {
        if policy.enabled && self.files.accepts_policy(&policy) {
            let mut gate = self.gate.lock().map_err(|_| "state store unavailable")?;
            if gate.restore != RestoreMode::Disabled {
                gate.restore = RestoreMode::Enabled;
                gate.frozen = false;
                return Ok(None);
            }
        }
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
            let accepted = if outcome.all_ok() {
                store.files.accept_generation(policy.generation)
            } else {
                Ok(())
            };
            let enabled = outcome.all_ok() && accepted.is_ok() && policy.enabled;
            let mut gate = store.gate.lock().map_err(|_| "state store unavailable")?;
            gate.restore = if accepted.is_err() {
                RestoreMode::Unknown
            } else if enabled {
                RestoreMode::Enabled
            } else {
                RestoreMode::Disabled
            };
            gate.frozen = false;
            accepted?;
            Ok(Some(outcome))
        })
        .await?
    }
}
