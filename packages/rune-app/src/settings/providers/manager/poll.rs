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

        let flight_result = self
            .flight
            .as_ref()
            .and_then(|(_, reply)| match reply.try_recv() {
                Ok(result) => Some(result),
                Err(codenomad_client::TryRecvError::Closed) => Some(Err(AuthError::Failed)),
                Err(codenomad_client::TryRecvError::Empty) => None,
            });
        if let Some(result) = flight_result {
            self.flight = None;
            let expected = target.revision().wrapping_add(self.refresh_nonce);
            if self.seen == Some(expected) {
                match result {
                    Ok(snap) => {
                        self.load_error = None;
                        self.snapshot_rev = Some(expected);
                        self.adopt_snapshot(snap, tx);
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

    fn adopt_snapshot(&mut self, snap: CatalogSnapshot, tx: &mut Tx) {
        let directory_changed = self.snapshot.as_ref().is_some_and(|prev| {
            !codenomad_client::same_server_path(&prev.directory, &snap.directory)
        });
        if directory_changed {
            self.close_connect_modal(tx);
            self.cancel_account_flight();
            self.renames.clear();
            self.account_errors.clear();
        } else if let Some(flow) = &mut self.connect {
            let provider = snap.providers.iter().find(|p| p.id == flow.provider_id);
            if let Some(provider) = provider
                && let Some(selected) = flow.selected_method()
                && let Some(index) = provider.methods.iter().position(|m| m == selected)
            {
                if provider.methods != flow.methods {
                    flow.methods.clone_from(&provider.methods);
                    flow.method_index = index;
                    self.open_picker = None;
                }
            } else {
                self.close_connect_modal(tx);
            }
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
        #[cfg(mobile)]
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::providers::manager::AccountAction;
    use codenomad_client::backend::Backend;
    use std::sync::Arc;

    fn test_target() -> Target {
        let mut backend = Backend::unauthenticated("http://127.0.0.1:1/").unwrap();
        backend.workspace = "ws1".into();
        backend.session = "ses1".into();
        Target {
            backend,
            workspace: "ws1".into(),
            session: Some("ses1".into()),
            owned_tab: false,
            revision: 0,
            mission_catalog: 0,
            location_epoch: 0,
            observed: None,
            observed_location_revision: 0,
            observed_upstream_healthy: true,
            authority: 0,
            native_authority: 0,
            online: true,
            native_online: true,
            stats: [0; 2],
            stats_status: None,
            integrations: 0,
            integrations_session: 0,
        }
    }

    #[test]
    fn closed_catalog_flight_clears_loading_sets_error_and_allows_retry() {
        let target = test_target();
        let wake: Waker = Arc::new(|| {});
        let mut tx = Tx::default();

        // Case 1: in-flight catalog load's sender drops while waiting on current revision.
        let mut manager = Manager::default();
        manager.expanded = true;
        manager.scope = Some((
            target.backend().client_id.clone(),
            "ws1".into(),
            Some("ses1".into()),
        ));
        manager.authority = target.provider_authority();
        manager.seen_location = Some(target.location_epoch());
        manager.seen = Some(0);
        let (cancel, _cancelled) = bounded(1);
        let (out, reply) = bounded(1);
        drop(out);
        manager.flight = Some((cancel, reply));
        manager.pending_account = Some(AccountAction::AutoSelect {
            integration_id: "openai".into(),
            enabled: true,
        });

        let changed = manager.poll(
            Some(&target),
            1.0,
            Some(&wake),
            &mut tx,
            true,
            |c: &mut Catalog| c,
        );
        assert!(changed, "closed flight channel must trigger state update");
        assert!(
            manager.flight.is_none(),
            "closed flight channel must not leave catalog stuck loading"
        );
        assert!(
            manager.load_error.is_some(),
            "closed flight channel on current revision must surface load_error"
        );
        assert!(
            manager.pending_account.is_none(),
            "closed flight channel must clear queued account actions"
        );

        // Case 2: a refresh bumped refresh_nonce before the old flight channel closed.
        manager.load_error = None;
        manager.refresh_nonce = 1;
        let (cancel, _cancelled) = bounded(1);
        let (out, reply) = bounded(1);
        drop(out);
        manager.flight = Some((cancel, reply));

        let changed = manager.poll(
            Some(&target),
            2.0,
            Some(&wake),
            &mut tx,
            false,
            |c: &mut Catalog| c,
        );
        assert!(changed);
        assert!(
            manager.flight.is_none(),
            "closed stale flight channel must clear flight"
        );
        assert!(
            manager.load_error.is_none(),
            "stale closed flight must not record load_error for a newer revision"
        );
    }
}
