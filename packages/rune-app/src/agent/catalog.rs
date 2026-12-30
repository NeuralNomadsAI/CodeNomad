//! Model, agent, and provider catalog reads for the conversation's active directory.
use super::{CatalogJob, Ui};

impl Ui {
    pub(super) fn dispatch_catalog_read(&mut self, directory: String, generation: u64) {
        match self
            .handle
            .catalog
            .try_send(CatalogJob::Models(directory, generation))
        {
            Ok(()) => self.catalog_reading = true,
            Err(error) if error.is_full() => {
                if let CatalogJob::Models(directory, _) = error.into_inner() {
                    self.catalog_trailing = Some(directory);
                }
            }
            Err(_) => {}
        }
    }

    pub(crate) fn request_agents_once(&mut self, now: f64, tx: &mut rune::Tx) {
        const MAX_EAGER_AGENT_ATTEMPTS: u8 = 3;
        const EAGER_RETRY_DELAY_SECS: f64 = 1.5;

        if self.scope_missing || !self.online || self.agents_reading {
            return;
        }
        let Some(directory) = self.catalog_directory.clone() else {
            return;
        };
        let key = (directory, self.catalog_generation);
        if self.agents_eager_scope.as_ref() != Some(&key) {
            self.agents_eager_scope = Some(key);
            self.agents_eager_done = false;
            self.agents_eager_attempts = 0;
            self.agents_eager_failed = false;
            self.agents_eager_retry_at = None;
        }
        if self.agents_eager_done || self.agents_eager_attempts >= MAX_EAGER_AGENT_ATTEMPTS {
            return;
        }
        if self.agents_eager_failed {
            let retry_at = *self
                .agents_eager_retry_at
                .get_or_insert(now + EAGER_RETRY_DELAY_SECS);
            if now < retry_at {
                tx.wake_after(std::time::Duration::from_secs_f64(
                    (retry_at - now).max(0.05),
                ));
                return;
            }
            self.agents_eager_failed = false;
            self.agents_eager_retry_at = None;
        }
        if self.try_request_agents() {
            self.agents_eager_done = true;
            self.agents_eager_attempts = self.agents_eager_attempts.saturating_add(1);
        }
    }

    pub fn request_agents(&mut self) {
        let _ = self.try_request_agents();
    }

    /// The agents changed; `listed` is a new list of them when another reader has one. The shown
    /// list stays until its replacement, and the session keeps its agent. `false`: ask again later.
    pub(crate) fn agents_changed(
        &mut self,
        listed: Option<(&str, Vec<codenomad_client::prompt_catalogue::Named>)>,
    ) -> bool {
        // A read under way may predate the change: ask again after its reply.
        if self.agents_reading {
            return false;
        }
        if let Some((directory, agents)) = listed
            && self.catalog_directory.as_deref() == Some(directory)
        {
            self.agents = agents;
            self.agents_directory = Some(directory.to_owned());
            return true;
        }
        // Never listed: the selector reads when it opens.
        if self.agents.is_empty() && self.agents_directory.is_none() {
            return true;
        }
        self.agents_directory = None;
        self.try_request_agents() || self.scope_missing || !self.online
    }

    /// The model or provider catalog changed on the server: refresh the current directory's model
    /// list while keeping the shown list and selected model intact until the replacement arrives.
    pub(crate) fn models_changed(&mut self) {
        if self.scope_missing || !self.online {
            return;
        }
        let Some(directory) = self.catalog_directory.clone() else {
            self.catalog_owed = true;
            return;
        };
        self.providers_directory = None;
        self.catalog_retry_attempts = 0;
        self.catalog_retry_at = None;
        self.refresh_catalog(directory);
    }

    /// Re-reads the model catalog when the Thinking selector opens without a valid list for the
    /// current directory (for example after a failed initial read or server restart).
    pub(crate) fn ensure_models_catalog(&mut self) {
        if self.scope_missing || !self.online || self.catalog_reading {
            return;
        }
        if self.models.is_empty()
            || self.catalog_error
            || self.models_directory != self.catalog_directory
        {
            self.models_changed();
        }
    }

    pub(super) fn try_request_agents(&mut self) -> bool {
        if self.scope_missing || !self.online || self.agents_reading {
            return false;
        }
        let Some(directory) = self.catalog_directory.clone() else {
            return false;
        };
        if self.agents_directory.as_deref() == Some(directory.as_str()) && !self.agents.is_empty() {
            return false;
        }
        if self
            .handle
            .catalog
            .try_send(CatalogJob::Agents(directory, self.catalog_generation))
            .is_ok()
        {
            self.agents_reading = true;
            return true;
        }
        false
    }

    pub fn request_providers(&mut self) {
        if self.scope_missing || !self.online || self.providers_reading {
            return;
        }
        let Some(directory) = self.catalog_directory.clone() else {
            return;
        };
        if self.providers_directory.as_deref() == Some(directory.as_str())
            && !self.provider_names.is_empty()
        {
            return;
        }
        if self
            .handle
            .catalog
            .try_send(CatalogJob::Providers(directory, self.catalog_generation))
            .is_ok()
        {
            self.providers_reading = true;
        }
    }

    pub(super) fn refresh_catalog(&mut self, directory: String) {
        self.catalog_generation = self.catalog_generation.wrapping_add(1);
        self.catalog_directory = Some(directory.clone());
        if self.catalog_reading {
            self.catalog_trailing = Some(directory);
            return;
        }
        self.dispatch_catalog_read(directory, self.catalog_generation);
    }

    pub(super) fn sync_catalog_scope(
        &mut self,
        session_known: bool,
        catalog_dir: Option<String>,
        force_refresh: bool,
    ) {
        if !session_known {
            if force_refresh {
                self.catalog_owed = true;
                self.catalog_error = true;
                self.sync_error();
            }
            return;
        }
        let force_refresh = std::mem::take(&mut self.catalog_owed) || force_refresh;
        let dir_changed = self.catalog_directory != catalog_dir;
        // Lists kept through a reattachment stay until the new read replaces them, under their
        // own folder only.
        let kept = self.lists_kept.take();
        if kept.or_else(|| self.catalog_directory.clone()) != catalog_dir {
            self.models.clear();
            self.agents.clear();
            self.provider_names.clear();
            self.models_directory = None;
            self.agents_directory = None;
            self.providers_directory = None;
            self.catalog_generation = self.catalog_generation.wrapping_add(1);
            self.catalog_trailing = None;
            self.catalog_directory = catalog_dir.clone();
        }
        if let Some(dir) = catalog_dir {
            if force_refresh || dir_changed {
                self.refresh_catalog(dir);
            }
            if self.picker {
                self.request_providers();
            }
        } else if force_refresh {
            self.catalog_error = true;
            self.sync_error();
        }
    }
}
