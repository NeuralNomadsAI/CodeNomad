use super::{AccountAction, AccountFlightOutcome, ErrorCopy, MAX_RENAME_LEN, Manager, RenameDraft};
use crate::{backend::Backend, platform};
use codenomad_client::{
    bounded,
    settings::provider_auth::{self, AuthError},
};
use rune::{TextEdit, Waker};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

impl Manager {
    pub(in crate::settings::providers) fn queue_account_action(&mut self, action: AccountAction) {
        if self.any_account_busy() || self.modal_open() || self.location_stale() {
            return;
        }
        self.account_errors.remove(action.integration_id());
        self.pending_account = Some(action);
    }

    pub(in crate::settings::providers) fn rename_draft(
        &self,
        integration_id: &str,
        credential_id: &str,
    ) -> Option<&RenameDraft> {
        self.renames
            .get(&(integration_id.to_owned(), credential_id.to_owned()))
    }

    pub(in crate::settings::providers) fn start_rename(
        &mut self,
        integration_id: &str,
        credential_id: &str,
        initial_label: &str,
    ) {
        let key = (integration_id.to_owned(), credential_id.to_owned());
        let entry = self.renames.entry(key).or_insert_with(|| RenameDraft {
            text: TextEdit::new(initial_label),
            dirty: false,
            editing: true,
            revision: 0,
        });
        entry.editing = true;
        if !entry.dirty {
            entry.text = TextEdit::new(initial_label);
        }
    }

    pub(in crate::settings::providers) fn rename_text_mut(
        &mut self,
        integration_id: &str,
        credential_id: &str,
    ) -> &mut TextEdit {
        let key = (integration_id.to_owned(), credential_id.to_owned());
        let entry = self.renames.entry(key).or_insert_with(|| RenameDraft {
            text: TextEdit::new(""),
            dirty: false,
            editing: true,
            revision: 0,
        });
        entry.dirty = true;
        entry.revision = entry.revision.wrapping_add(1);
        &mut entry.text
    }

    pub(in crate::settings::providers) fn submit_rename(
        &mut self,
        integration_id: &str,
        credential_id: &str,
    ) {
        if self.account_flight.is_some() || self.pending_account.is_some() || self.modal_open() {
            return;
        }
        let key = (integration_id.to_owned(), credential_id.to_owned());
        let Some(draft) = self.renames.get(&key) else {
            return;
        };
        let trimmed = draft.text.text.trim();
        if !draft.dirty
            || trimmed.is_empty()
            || trimmed.chars().take(MAX_RENAME_LEN + 1).count() > MAX_RENAME_LEN
        {
            return;
        }
        let action = AccountAction::Rename {
            integration_id: integration_id.to_owned(),
            credential_id: credential_id.to_owned(),
            label: trimmed.to_owned(),
            edit_revision: draft.revision,
        };
        self.queue_account_action(action);
    }

    pub(in crate::settings::providers) fn cancel_rename(
        &mut self,
        integration_id: &str,
        credential_id: &str,
    ) {
        self.renames
            .remove(&(integration_id.to_owned(), credential_id.to_owned()));
    }

    pub(super) fn cancel_account_flight(&mut self) {
        self.pending_account = None;
        if let Some((_, cancel_tx, flag, _rx)) = self.account_flight.take() {
            flag.store(true, Ordering::Release);
            drop(cancel_tx);
        }
    }

    pub(super) fn poll_account_flight(&mut self) -> bool {
        let Some((action, _, _, rx)) = &self.account_flight else {
            return false;
        };
        let outcome = match rx.try_recv() {
            Ok(out) => Some(out),
            Err(codenomad_client::TryRecvError::Closed) => {
                Some(AccountFlightOutcome::Failed(AuthError::Failed))
            }
            Err(codenomad_client::TryRecvError::Empty) => None,
        };
        let Some(outcome) = outcome else {
            return false;
        };
        let _ = action;
        let (action, _, _, _) = self.account_flight.take().unwrap();
        let integration_id = action.integration_id().to_owned();
        match outcome {
            AccountFlightOutcome::Done => {
                self.account_errors.remove(&integration_id);
                if let AccountAction::Rename {
                    integration_id,
                    credential_id,
                    edit_revision,
                    ..
                } = action
                    && let Some(draft) = self.renames.get_mut(&(integration_id, credential_id))
                    && draft.revision == edit_revision
                {
                    draft.dirty = false;
                    draft.editing = false;
                }
            }
            AccountFlightOutcome::AutoSelect(selection) => {
                self.account_errors.remove(&integration_id);
                if let Some(snap) = &mut self.snapshot
                    && let Some(prov) = snap.providers.iter_mut().find(|p| p.id == integration_id)
                {
                    prov.account_selection = selection;
                }
            }
            AccountFlightOutcome::Failed(err) => {
                #[cfg(target_os = "android")]
                {
                    self.unconfirmed_write = true;
                }
                self.account_errors
                    .insert(integration_id, account_error_copy(err));
            }
        }
        self.request_refresh();
        true
    }

    pub(super) fn start_pending_account(
        &mut self,
        backend: &Backend,
        workspace: &str,
        wake: &Waker,
    ) -> bool {
        if self.account_flight.is_some() {
            return false;
        }
        let Some(action) = self.pending_account.take() else {
            return false;
        };
        let Some(directory) = self.snapshot.as_ref().map(|s| s.directory.clone()) else {
            return false;
        };
        let (cancel_tx, cancelled) = bounded(1);
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel_cl = cancel_flag.clone();
        let (out, rx) = bounded(1);
        let (backend_cl, ws_cl, wake_cl) = (backend.clone(), workspace.to_owned(), wake.clone());
        let action_cl = action.clone();
        self.account_flight = Some((action, cancel_tx, cancel_flag, rx));
        #[cfg(target_os = "android")]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            if cancel_cl.load(Ordering::Acquire) {
                return;
            }
            #[cfg(target_os = "android")]
            if crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                .await
                .is_err()
            {
                if out
                    .send(AccountFlightOutcome::Failed(AuthError::Failed))
                    .await
                    .is_ok()
                {
                    wake_cl();
                }
                return;
            }
            let Some(outcome) = platform::reads::cancellable(&cancelled, async {
                match action_cl {
                    AccountAction::Activate { credential_id, .. } => {
                        match provider_auth::activate_credential(
                            &backend_cl,
                            &ws_cl,
                            &directory,
                            &credential_id,
                        )
                        .await
                        {
                            Ok(()) => AccountFlightOutcome::Done,
                            Err(err) => AccountFlightOutcome::Failed(err),
                        }
                    }
                    AccountAction::Rename {
                        credential_id,
                        label,
                        ..
                    } => match provider_auth::rename_credential(
                        &backend_cl,
                        &ws_cl,
                        &directory,
                        &credential_id,
                        &label,
                    )
                    .await
                    {
                        Ok(()) => AccountFlightOutcome::Done,
                        Err(err) => AccountFlightOutcome::Failed(err),
                    },
                    AccountAction::Remove { credential_id, .. } => {
                        match provider_auth::remove_credential(
                            &backend_cl,
                            &ws_cl,
                            &directory,
                            &credential_id,
                        )
                        .await
                        {
                            Ok(()) => AccountFlightOutcome::Done,
                            Err(err) => AccountFlightOutcome::Failed(err),
                        }
                    }
                    AccountAction::AutoSelect {
                        integration_id,
                        enabled,
                    } => match provider_auth::set_account_auto_select(
                        &backend_cl,
                        &ws_cl,
                        &directory,
                        &integration_id,
                        enabled,
                    )
                    .await
                    {
                        Ok(sel) => AccountFlightOutcome::AutoSelect(sel),
                        Err(err) => AccountFlightOutcome::Failed(err),
                    },
                }
            })
            .await
            else {
                return;
            };
            if out.send(outcome).await.is_ok() {
                wake_cl();
            }
        });
        true
    }
}

fn account_error_copy(err: AuthError) -> ErrorCopy {
    match err {
        AuthError::Unsupported => ErrorCopy::Key("integrations.connection.unsupported"),
        AuthError::Message(msg) => ErrorCopy::Raw(msg),
        AuthError::Failed => ErrorCopy::Key("settings.accounts.error"),
    }
}
