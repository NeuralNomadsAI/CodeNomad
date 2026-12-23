use super::{
    RestoreMode, Result, Store,
    windows::{self, ProfileUpdate, RestorePolicy},
};

impl Store {
    pub(crate) fn needs_profile_policy(&self, policy: &RestorePolicy) -> bool {
        self.files.restore_profile.is_some()
            && (!self.files.accepts_policy(policy)
                || self.gate.lock().is_ok_and(|gate| {
                    gate.restore == RestoreMode::Unknown
                        || (gate.restore == RestoreMode::Enabled) != policy.enabled
                }))
    }

    pub(crate) async fn apply_profile_policy(
        &self,
        policy: RestorePolicy,
    ) -> Result<ProfileUpdate> {
        let store = self.clone();
        tokio::task::spawn_blocking(move || {
            let result = store.reconcile_policy(policy);
            let mut gate = store.gate.lock().map_err(|_| "state store unavailable")?;
            gate.restore = match &result {
                Ok(ProfileUpdate::Superseded) => gate.restore,
                Ok(ProfileUpdate::Reload) => RestoreMode::Enabled,
                // Only the same policy can finish this clear. Disabled would let the Settings
                // switch purge the rest under a new generation and lose the pending policy.
                Ok(ProfileUpdate::Cleared { outcome, .. }) if !outcome.all_ok() => {
                    RestoreMode::Unknown
                }
                Ok(ProfileUpdate::Cleared { policy, .. }) if policy.enabled => RestoreMode::Enabled,
                Ok(ProfileUpdate::Cleared { .. }) => RestoreMode::Disabled,
                Err(_) => RestoreMode::Unknown,
            };
            gate.frozen = false;
            result
        })
        .await?
    }

    fn reconcile_policy(&self, policy: RestorePolicy) -> Result<ProfileUpdate> {
        // The watcher can see a new generation before a local command enables its marker.
        let profile = self
            .files
            .restore_profile
            .as_deref()
            .ok_or("missing window profile")?;
        if windows::policy(profile)? != policy || !self.needs_profile_policy(&policy) {
            return Ok(ProfileUpdate::Superseded);
        }
        if policy.enabled
            && self.files.accepts_policy(&policy)
            && self
                .gate
                .lock()
                .map_err(|_| "state store unavailable")?
                .restore
                == RestoreMode::Unknown
        {
            return Ok(ProfileUpdate::Reload);
        }
        let outcome = Self::remove_startup_files(
            &self.files,
            None,
            &self.state_lock,
            &self.file_drafts_lock,
            &self.staged,
            &self.file_drafts_queue,
            false,
        );
        if outcome.all_ok() {
            self.files.accept_generation(policy.generation.clone())?;
        }
        Ok(ProfileUpdate::Cleared { policy, outcome })
    }
}
