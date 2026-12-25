use super::super::cleanup;
use super::{
    Action, Edit, EntryWriteOutcome, Review, TidyState, UNAVAILABLE, location_stamp, scope_slot,
};
use crate::settings::providers::Target;
use codenomad_client::settings::memory::Scope;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

impl Review {
    pub fn revoke_authority(&self) {
        self.authority.fetch_add(1, Ordering::SeqCst);
        self.cleanup_token.fetch_add(1, Ordering::SeqCst);
        self.enabled_token.fetch_add(1, Ordering::SeqCst);
    }

    pub fn revoke_cleanup_disable(&mut self) {
        self.enabled_token.fetch_add(1, Ordering::SeqCst);
        self.cleanup_token.fetch_add(1, Ordering::SeqCst);
        self.tidy = None;
        self.cleanup = None;
        self.mark_active_tidy_interrupted();
    }

    pub(super) fn mark_active_tidy_interrupted(&mut self) {
        for slot in 0..2 {
            if matches!(self.tidy_state[slot], TidyState::Active(_)) {
                self.tidy_state[slot] = TidyState::Failed;
            }
        }
    }

    pub fn begin_visit(&mut self) {
        self.seen.begin_visit();
        self.cleanup_token.fetch_add(1, Ordering::SeqCst);
        self.tidy_state = [TidyState::Idle; 2];
    }

    pub fn on_authentication_required(&mut self) {
        self.unverified = true;
        self.epoch = self.epoch.wrapping_add(1);
        self.cleanup_token.fetch_add(1, Ordering::SeqCst);
        self.flight = None;
        if let Some((edit, _, _)) = self.pending.take() {
            self.write_result = Some((edit, EntryWriteOutcome::Refused(UNAVAILABLE)));
        }
        self.tidy = None;
        self.cleanup = None;
        self.mark_active_tidy_interrupted();
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn bind_seen(&mut self, store: Option<crate::platform::storage::Store>) {
        self.seen.bind(store);
    }

    #[cfg(mobile)]
    pub fn has_seen_store(&self) -> bool {
        self.seen.has_store()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn seen_store(&self) -> Option<crate::platform::storage::Store> {
        self.seen.store()
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn take_seen_store(&mut self) -> Option<crate::platform::storage::Store> {
        self.seen.take_store()
    }

    pub fn active_scope(&self, project: Option<&Target>) -> Scope {
        self.scope(project)
    }

    pub(super) fn scope(&self, project: Option<&Target>) -> Scope {
        self.scope.unwrap_or(if project.is_some() {
            Scope::Project
        } else {
            Scope::Global
        })
    }

    pub fn suspend(&mut self) {
        self.epoch = self.epoch.wrapping_add(1);
        self.cleanup_token.fetch_add(1, Ordering::SeqCst);
        self.scope_open = false;
        self.tidy_help_open = false;
        self.key = None;
        self.snapshot = None;
        self.entry_times.clear();
        self.flight = None;
        self.failed = None;
        if let Some((edit, _, _)) = self.pending.take() {
            self.write_result = Some((
                edit,
                EntryWriteOutcome::Refused("settings.memory.error.conflict"),
            ));
        }
        self.tidy = None;
        self.cleanup = None;
        self.mark_active_tidy_interrupted();
    }

    pub fn dismiss_overlay(&mut self) -> bool {
        let closed = self.scope_open || self.tidy_help_open;
        self.scope_open = false;
        self.tidy_help_open = false;
        closed
    }

    pub fn invalidate(&mut self) {
        self.refresh = true;
    }

    pub fn action(
        &mut self,
        action: Action,
        project: Option<&Target>,
        prefs_authority: &Arc<AtomicU64>,
    ) {
        match action {
            Action::ToggleScopePicker => {
                if !self.writing() {
                    self.scope_open = !self.scope_open;
                    self.tidy_help_open = false;
                }
            }
            Action::CloseScopePicker => {
                self.scope_open = false;
            }
            Action::ToggleTidyHelp => {
                self.tidy_help_open = !self.tidy_help_open;
                self.scope_open = false;
            }
            Action::Fold => {
                self.scope_open = false;
                self.tidy_help_open = false;
                self.expanded = !self.expanded;
                if let Some((key, list)) = self.key.as_ref().zip(self.snapshot.as_ref()) {
                    self.seen.observe(key.owner.seen_key(), list, self.expanded);
                }
            }
            Action::Scope(scope)
                if scope != self.scope(project)
                    && (scope != Scope::Project || project.is_some()) =>
            {
                self.suspend();
                self.scope = Some(scope);
            }
            Action::Scope(_) => {
                self.scope_open = false;
            }
            Action::Retry => self.invalidate(),
            Action::Write(edit, fields)
                if !self.writing()
                    && self.writable(&edit)
                    && (edit.key.scope == Scope::Global
                        || self.location == project.map(location_stamp)) =>
            {
                let admitted_gen = prefs_authority.load(Ordering::SeqCst);
                self.write_result = None;
                self.pending = Some((edit, fields, admitted_gen));
            }
            Action::Tidy => self.tidy = self.cleanup_intent(project, prefs_authority),
            Action::ConfirmTidy(expected, accept) if self.tidy.as_ref() == Some(&expected) => {
                let intent = self.tidy.take();
                // Consume consent before publishing; a second activation cannot start this run.
                if accept && intent == self.cleanup_intent(project, prefs_authority) {
                    if let Some(ref confirmed) = intent {
                        self.tidy_state[scope_slot(confirmed.scope)] =
                            TidyState::Active(confirmed.cleanup_token_gen);
                    }
                    self.cleanup = intent;
                }
            }
            _ => {}
        }
    }

    pub(super) fn can_tidy(&self, project: Option<&Target>) -> bool {
        let Some(list) = self.snapshot.as_ref() else {
            return false;
        };
        let Some(key) = self.key.as_ref() else {
            return false;
        };
        if !project.is_some_and(Target::online) || self.location != project.map(location_stamp) {
            return false;
        }
        !self.unverified
            && !self.refresh
            && self.tidy_state[scope_slot(key.scope)] == TidyState::Idle
            && !self.writing()
            && self.flight.is_none()
            && self.failed.is_none()
            && list.cleanup_writable
            && list.cleanup_directory.is_some()
            && list.entries.iter().any(|entry| !entry.flagged)
    }

    fn cleanup_intent(
        &self,
        project: Option<&Target>,
        prefs_authority: &Arc<AtomicU64>,
    ) -> Option<cleanup::Intent> {
        if !self.can_tidy(project) {
            return None;
        }
        let list = self.snapshot.as_ref()?;
        let key = self.key.as_ref()?;
        let (workspace, session) = project.filter(|p| p.online())?.location();
        let directory = list.cleanup_directory.clone()?;
        Some(cleanup::Intent {
            epoch: self.epoch,
            connection: key.owner.client_id().to_owned(),
            workspace: workspace.into(),
            session: session.map(str::to_owned),
            directory,
            scope: key.scope,
            namespace: list.scope_key.clone(),
            authority: prefs_authority.clone(),
            authority_gen: prefs_authority.load(Ordering::SeqCst),
            cleanup_token: self.cleanup_token.clone(),
            cleanup_token_gen: self.cleanup_token.load(Ordering::SeqCst),
            enabled_token: self.enabled_token.clone(),
            enabled_token_gen: self.enabled_token.load(Ordering::SeqCst),
        })
    }

    pub fn take_cleanup(&mut self) -> Option<cleanup::Intent> {
        self.cleanup.take()
    }

    pub fn cleanup_current(&self, intent: &cleanup::Intent) -> bool {
        !self.unverified
            && Arc::ptr_eq(&self.cleanup_token, &intent.cleanup_token)
            && self.tidy_state[scope_slot(intent.scope)]
                == TidyState::Active(intent.cleanup_token_gen)
            && self.epoch == intent.epoch
            && intent.token_valid()
            && self.snapshot.as_ref().is_some_and(|list| {
                list.scope_key == intent.namespace
                    && list.cleanup_directory.as_ref() == Some(&intent.directory)
            })
            && self.key.as_ref().is_some_and(|key| {
                key.owner.client_id() == intent.connection
                    && key.scope == intent.scope
                    && key.context.as_ref().is_some_and(|(workspace, session)| {
                        *workspace == intent.workspace && *session == intent.session
                    })
            })
    }

    pub fn cleanup_prompting(&mut self, intent: &cleanup::Intent) {
        let slot = scope_slot(intent.scope);
        if Arc::ptr_eq(&self.cleanup_token, &intent.cleanup_token)
            && self.tidy_state[slot] == TidyState::Active(intent.cleanup_token_gen)
        {
            self.tidy_state[slot] = TidyState::Prompting(intent.cleanup_token_gen);
        }
    }

    pub fn cleanup_failed(&mut self, intent: &cleanup::Intent) {
        let slot = scope_slot(intent.scope);
        if Arc::ptr_eq(&self.cleanup_token, &intent.cleanup_token)
            && matches!(
                self.tidy_state[slot],
                TidyState::Active(token) | TidyState::Prompting(token)
                    if token == intent.cleanup_token_gen
            )
        {
            self.tidy_state[slot] = TidyState::Failed;
        }
    }

    pub fn cleanup_succeeded(&mut self, intent: &cleanup::Intent) {
        let slot = scope_slot(intent.scope);
        if Arc::ptr_eq(&self.cleanup_token, &intent.cleanup_token)
            && self.tidy_state[slot] == TidyState::Prompting(intent.cleanup_token_gen)
        {
            self.tidy_state[slot] = TidyState::Succeeded;
        }
    }

    pub fn is_current(&self, edit: &Edit) -> bool {
        self.key
            .as_ref()
            .is_some_and(|key| key.same_target(&edit.key))
            && self.snapshot.as_ref().is_some_and(|list| {
                list.scope_key == edit.namespace
                    && list.entries.iter().any(|entry| {
                        entry.id == edit.entry.id && entry.revision == edit.entry.revision
                    })
            })
    }

    pub fn failed(&self) -> Option<&'static str> {
        self.failed
    }

    pub fn loading(&self) -> bool {
        self.flight.is_some() || self.refresh
    }

    pub fn writable(&self, edit: &Edit) -> bool {
        self.is_current(edit)
            && !self.unverified
            && !self.refresh
            && self.failed.is_none()
            && self.flight.is_none()
            && self.snapshot.as_ref().is_some_and(|list| {
                edit.key.scope == Scope::Global || list.cleanup_directory.is_some()
            })
    }

    pub fn cancel_cleanup_confirmation(&mut self) -> bool {
        self.tidy.take().is_some()
    }

    pub fn writing(&self) -> bool {
        self.pending.is_some() || self.write.is_some()
    }

    #[cfg(any(not(target_arch = "wasm32"), test))]
    pub fn has_unconfirmed_write(&self) -> bool {
        self.writing() || !self.unconfirmed_writes.is_empty()
    }

    #[cfg(any(mobile, test))]
    pub fn acknowledge_unconfirmed_write(&mut self) {
        self.unconfirmed_writes.clear();
    }

    pub fn write_result(&self, edit: &Edit) -> Option<Result<(), &'static str>> {
        self.write_result
            .as_ref()
            .filter(|(sent, _)| {
                sent.key.same_target(&edit.key)
                    && sent.namespace == edit.namespace
                    && sent.entry.id == edit.entry.id
                    && sent.entry.revision == edit.entry.revision
            })
            .map(|(_, result)| match result {
                EntryWriteOutcome::Confirmed => Ok(()),
                EntryWriteOutcome::Refused(error) | EntryWriteOutcome::Uncertain(error) => {
                    Err(*error)
                }
            })
    }

    pub fn reconciling(&self) -> bool {
        self.flight.is_some()
            && matches!(
                self.write_result,
                Some((_, EntryWriteOutcome::Uncertain(_)))
            )
    }
}
