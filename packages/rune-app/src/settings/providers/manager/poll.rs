use super::{ErrorCopy, Manager};
use crate::{
    platform,
    settings::providers::{Catalog, Target},
};
use codenomad_client::{
    bounded,
    settings::provider_auth::{self, AuthError, CatalogSnapshot},
};
use rune::{TextEdit, Tx, Waker};

impl Manager {
    pub(in crate::settings::providers) fn poll<S: 'static>(
        &mut self,
        target: Option<&Target>,
        now: f64,
        wake: Option<&Waker>,
        tx: &mut Tx,
        visible: bool,
        access: fn(&mut S) -> &mut Catalog,
    ) -> bool {
        self.clock = now;
        let Some((target, wake)) = target
            .zip(wake)
            .filter(|(target, _)| self.expanded && target.online())
        else {
            let changed = self.seen.is_some()
                || self.flight.is_some()
                || self.connect.is_some()
                || self.account_flight.is_some();
            if changed {
                self.cancel_remote_attempt();
                self.cancel_account_flight();
                let expanded = self.expanded;
                *self = Self {
                    expanded,
                    ..Self::default()
                };
            }
            return changed;
        };

        let mut changed = false;
        let (workspace, session) = target.location();
        let backend = target.backend();
        if self.scope.as_ref().is_none_or(|(client, ws, ses)| {
            client != &backend.client_id || ws != workspace || ses.as_deref() != session
        }) || self.authority != target.provider_authority()
            || self.seen_location != Some(target.location_epoch())
        {
            self.cancel_remote_attempt();
            self.cancel_account_flight();
            *self = Self {
                expanded: true,
                scope: Some((
                    backend.client_id.clone(),
                    workspace.to_owned(),
                    session.map(str::to_owned),
                )),
                authority: target.provider_authority(),
                seen_location: Some(target.location_epoch()),
                clock: now,
                ..Self::default()
            };
            changed = true;
        }

        if self.oauth_launch_tracked && self.oauth_link.failed() {
            self.oauth_launch_tracked = false;
            if let Some(flow) = &mut self.connect {
                flow.launch_blocked = true;
                changed = true;
            }
        }

        if let Some(result) = self
            .flight
            .as_ref()
            .and_then(|(_, reply)| reply.try_recv().ok())
        {
            self.flight = None;
            let expected = target.revision().wrapping_add(self.refresh_nonce);
            if self.seen == Some(expected) {
                match result {
                    Ok(snap) => {
                        self.load_error = None;
                        self.snapshot_rev = Some(expected);
                        self.adopt_snapshot(snap);
                    }
                    Err(err) => {
                        self.load_error = Some(load_error_copy(err));
                        self.pending_account = None;
                        if let Some(flow) = &mut self.connect {
                            flow.pending_submit = false;
                            flow.pending_code_submit = false;
                            flow.close_pending_popup();
                        }
                    }
                }
            }
            changed = true;
        }

        changed |= self.poll_account_flight();
        changed |= self.poll_auth_flight(now, tx);
        changed |= self.poll_attempt_flight(now, tx);

        let desired_rev = target.revision().wrapping_add(self.refresh_nonce);
        if (visible || self.has_queued_user_write())
            && self.flight.is_none()
            && self.seen != Some(desired_rev)
        {
            let (cancel, cancelled) = bounded(1);
            let (out, reply) = bounded(1);
            let (backend_cl, ws_cl, ses_cl, wake_cl) = (
                backend.clone(),
                workspace.to_owned(),
                session.map(str::to_owned),
                wake.clone(),
            );
            self.seen = Some(desired_rev);
            self.flight = Some((cancel, reply));
            self.load_error = None;
            platform::spawn(async move {
                if let Some(result) = platform::reads::cancellable(
                    &cancelled,
                    provider_auth::load_catalog(&backend_cl, &ws_cl, ses_cl.as_deref()),
                )
                .await
                    && out.send(result).await.is_ok()
                {
                    wake_cl();
                }
            });
            changed = true;
        }

        let location_fresh = self.snapshot_rev == Some(desired_rev) && self.flight.is_none();
        if location_fresh {
            changed |= self.start_pending_account(backend, workspace, wake);
        }
        changed |= self.drive_connect_flow(target, location_fresh, now, wake, tx, access);
        changed
    }

    fn adopt_snapshot(&mut self, snap: CatalogSnapshot) {
        let directory_changed = self.snapshot.as_ref().is_some_and(|prev| {
            !codenomad_client::same_server_path(&prev.directory, &snap.directory)
        });
        if directory_changed {
            self.cancel_remote_attempt();
            self.cancel_account_flight();
            if let Some(mut flow) = self.connect.take() {
                flow.wipe_secrets();
            }
            self.renames.clear();
            self.account_errors.clear();
            self.open_picker = None;
            self.oauth_link.clear();
            self.oauth_launch_tracked = false;
        }
        // Keep active rename drafts intact across refreshes; only drop drafts whose credential disappeared.
        self.renames.retain(|(prov_id, cred_id), draft| {
            let exists = snap.providers.iter().any(|p| {
                p.id == *prov_id
                    && p.connections
                        .iter()
                        .any(|c| c.credential_id() == Some(cred_id.as_str()))
            });
            if exists
                && !draft.dirty
                && let Some(label) =
                    snap.providers
                        .iter()
                        .find(|p| p.id == *prov_id)
                        .and_then(|p| {
                            p.connections.iter().find_map(|c| {
                                match c {
                                codenomad_client::settings::provider_auth::Connection::Credential {
                                    id,
                                    label,
                                    ..
                                } if id == cred_id => Some(label.as_str()),
                                _ => None,
                            }
                            })
                        })
            {
                draft.text = TextEdit::new(label);
            }
            exists
        });
        let still_configurable = self.selected_provider_id.as_deref().is_some_and(|sel| {
            snap.providers
                .iter()
                .any(|p| p.id == sel && p.is_configurable())
        });
        if !still_configurable {
            self.selected_provider_id = snap
                .providers
                .iter()
                .find(|p| p.is_configurable())
                .map(|p| p.id.clone());
        }
        #[cfg(target_os = "android")]
        if self.auth_flight.is_none() && self.account_flight.is_none() {
            self.unconfirmed_write = false;
        }
        self.snapshot = Some(snap);
    }
}

fn load_error_copy(err: AuthError) -> ErrorCopy {
    match err {
        AuthError::Unsupported => ErrorCopy::Key("integrations.connection.unsupported"),
        AuthError::Message(msg) => ErrorCopy::Raw(msg),
        AuthError::Failed => ErrorCopy::Key("settings.providers.errors.loadFailed"),
    }
}
