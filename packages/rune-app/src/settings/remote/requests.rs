//! Attested snapshot and mutation requests for Settings -> Remote Access.
use super::{Action, ErrorText, Mutation, Remote, Reply, SnapshotRead, Starting, can_stop};
use crate::{
    backend::Backend,
    platform,
    settings::{Preferences, ServerOwner},
};
use codenomad_client::{
    bounded,
    settings::remote::{self, TunnelState},
};
use rune::Waker;

async fn snapshot(backend: &Backend) -> Result<SnapshotRead, remote::Error> {
    let status = remote::status(backend).await?;
    let (devices, devices_error) = if status.manageable {
        match remote::devices(backend).await {
            Ok(devices) => (devices, None),
            Err(err) => (None, Some(err)),
        }
    } else {
        (None, None)
    };
    Ok(SnapshotRead {
        status,
        devices,
        devices_error,
        verified: true,
    })
}

impl Remote {
    pub(super) fn start(
        &mut self,
        prefs: &Preferences,
        backend: &Backend,
        wake: &Waker,
        action: Action,
    ) {
        if !self.matches_backend(prefs, backend) {
            return;
        }
        let action = if matches!(action, Action::Stop)
            && let Some(start) = self.starting.take()
        {
            self.flight = None;
            Action::CancelStart(start.id)
        } else {
            action
        };
        let is_refresh = matches!(action, Action::Refresh { .. });
        let is_cancel = matches!(action, Action::CancelStart(..));
        if self.flight.is_some() || (self.starting.is_some() && !is_refresh) {
            return;
        }
        if !is_refresh
            && !is_cancel
            && (!self.snapshot_verified || self.needs_read || !self.detached_mutations.is_empty())
        {
            return;
        }
        let eligible =
            match &action {
                Action::Refresh { .. } => true,
                Action::CancelStart(..) => true,
                Action::Start => {
                    self.server.is_local()
                        && self.snapshot.as_ref().is_some_and(|(status, _)| {
                            status.manageable
                                && status.can_manage_tunnel()
                                && !status.disabled_by_administrator
                                && !status.enabled
                        })
                }
                Action::Stop => {
                    self.server.is_local()
                        && self.snapshot.as_ref().is_some_and(|(status, _)| {
                            status.can_manage_tunnel() && can_stop(status)
                        })
                }
                Action::SetPreviews(_) => self.snapshot.as_ref().is_some_and(|(status, _)| {
                    status.manageable && !status.disabled_by_administrator
                }),
                Action::PairTunnel => self.snapshot.as_ref().is_some_and(|(status, _)| {
                    status.manageable
                        && !status.disabled_by_administrator
                        && status.enabled
                        && status.state == TunnelState::Connected
                        && status.remote_url.is_some()
                }),
                Action::PairDirect => self.snapshot.as_ref().is_some_and(|(status, _)| {
                    status.manageable
                        && !status.disabled_by_administrator
                        && self.selected_direct_origin(status).is_some()
                }),
                Action::Revoke(id) => {
                    self.devices_verified
                        && self.snapshot.as_ref().is_some_and(|(status, devices)| {
                            status.manageable
                                && devices.as_ref().is_some_and(|devices| {
                                    devices.iter().any(|device| device.id == *id)
                                })
                        })
                }
                Action::Rename(id, name) => {
                    self.devices_verified
                        && codenomad_client::pairing::validate_device_name(name).is_some()
                        && self.snapshot.as_ref().is_some_and(|(status, devices)| {
                            status.manageable
                                && devices.as_ref().is_some_and(|devices| {
                                    devices.iter().any(|device| {
                                        device.id == *id && !device.revocation_pending
                                    })
                                })
                        })
                }
            };
        if !eligible {
            return;
        }
        self.direct_origin_open = false;
        self.recheck = None;
        if matches!(action, Action::Refresh { explicit: true } | Action::Start) {
            self.consecutive_poll_errors = 0;
        }
        if !is_refresh {
            self.mutation_error = None;
            self.error = None;
        }
        self.explicit_refresh = matches!(action, Action::Refresh { explicit: true });
        let flight_stamp = Self::current_stamp(prefs, backend);
        let expected_server = flight_stamp.1.clone();
        let verify_start = self.start_pairing.is_some();
        let prepared_gen = flight_stamp.2;
        let prepared_stream_epoch = flight_stamp.3;
        let prefs_auth = prefs.authority_handle();
        let prefs_gen = flight_stamp.4;
        let pairing_origin = self.snapshot.as_ref().and_then(|(status, _)| match action {
            Action::PairDirect => self.selected_direct_origin(status).map(str::to_owned),
            Action::PairTunnel => status.remote_url.clone(),
            _ => None,
        });
        let (cancel, cancelled) = bounded(1);
        let (out, input) = bounded(1);
        let start_id = if matches!(action, Action::Start) {
            let Ok(id) = codenomad_client::http::random_uuid_v4() else {
                self.error = Some(ErrorText::Key("remoteControl.state.error"));
                return;
            };
            self.starting = Some(Starting {
                id: id.clone(),
                flight: (flight_stamp, None, input),
            });
            self.sync_status_poll(wake);
            Some(id)
        } else {
            self.flight = Some((flight_stamp, is_refresh.then_some(cancel), input));
            None
        };
        let (backend, wake) = (backend.clone(), wake.clone());
        match &action {
            Action::Start => {}
            Action::Stop | Action::CancelStart(..) => self.unconfirmed = Some(Mutation::Stop),
            Action::SetPreviews(enabled) => {
                self.unconfirmed = Some(Mutation::SetPreviews(*enabled))
            }
            Action::PairTunnel | Action::PairDirect => {
                self.clear_pairing();
                self.unconfirmed = Some(Mutation::Pair);
            }
            Action::Revoke(id) => self.unconfirmed = Some(Mutation::Revoke(id.clone(), None)),
            Action::Rename(id, name) => {
                let expected = codenomad_client::pairing::validate_device_name(name)
                    .unwrap_or_else(|| name.trim().to_owned());
                self.unconfirmed = Some(Mutation::Rename(id.clone(), expected, None));
            }
            Action::Refresh { .. } => {}
        }
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let still_ok = || {
                prefs_auth.load(std::sync::atomic::Ordering::SeqCst) == prefs_gen
                    && backend.client.drop_generation() == prepared_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let attest = || async {
                still_ok()
                    && (!backend.client.tracks_server_attestation()
                        || backend.attest_server().await.is_ok())
                    && still_ok()
            };
            #[cfg(mobile)]
            let marker_ok = if matches!(action, Action::Refresh { .. }) {
                true
            } else {
                crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_ok()
            };
            #[cfg(not(mobile))]
            let marker_ok = true;
            let attest_ref = &attest;
            let sanitize_err = |err: remote::Error| async move {
                match err {
                    remote::Error::Server(msg) if attest_ref().await => remote::Error::Server(msg),
                    remote::Error::Server(_) => remote::Error::Transport,
                    other => other,
                }
            };
            let result = if !marker_ok {
                match action {
                    Action::Start => Reply::Started(Err(remote::Error::Transport)),
                    Action::Stop | Action::CancelStart(..) | Action::SetPreviews(_) => {
                        Reply::Status(Err(remote::Error::Transport))
                    }
                    Action::PairTunnel | Action::PairDirect => {
                        Reply::Pairing(Err(remote::Error::Transport))
                    }
                    Action::Revoke(_) | Action::Rename(_, _) | Action::Refresh { .. } => {
                        Reply::Snapshot(Err(remote::Error::Transport), None)
                    }
                }
            } else {
                match action {
                    Action::Refresh { .. } => {
                        let task = async {
                            if !attest().await {
                                return Err(remote::Error::Transport);
                            }
                            match snapshot(&backend).await {
                                Ok(mut read) => {
                                    read.verified = attest().await;
                                    if read.verified && verify_start {
                                        // The final status ties the active link to the attested server.
                                        read.status = remote::status(&backend)
                                            .await
                                            .map_err(|_| remote::Error::Transport)?;
                                        read.verified = still_ok()
                                            && expected_server.as_deref().is_none_or(|expected| {
                                                read.status.server_id.as_deref().map_or(
                                                    read.status.tunnel_pairing_id.is_none(),
                                                    |server| server == expected,
                                                )
                                            });
                                    }
                                    if !read.verified {
                                        read.devices_error =
                                            read.devices_error.map(|_| remote::Error::Transport);
                                    }
                                    Ok(read)
                                }
                                Err(err) => Err(sanitize_err(err).await),
                            }
                        };
                        let Some(result) = platform::reads::cancellable(&cancelled, task).await
                        else {
                            return;
                        };
                        Reply::Snapshot(result, None)
                    }
                    Action::Start => {
                        if let Some(id) = start_id.filter(|_| still_ok())
                            && attest().await
                        {
                            match remote::start(&backend, &id).await {
                                Ok(started) if attest().await => Reply::Started(Ok(started)),
                                Ok(_) => Reply::Started(Err(remote::Error::Transport)),
                                Err(err) => Reply::Started(Err(sanitize_err(err).await)),
                            }
                        } else {
                            Reply::Started(Err(remote::Error::Transport))
                        }
                    }
                    action @ (Action::Stop | Action::CancelStart(..)) => {
                        let result = if !attest().await {
                            Err(remote::Error::Transport)
                        } else if let Action::CancelStart(id) = action {
                            remote::cancel_start(&backend, &id).await
                        } else {
                            remote::stop(&backend).await
                        };
                        match result {
                            Ok(status) if attest().await => Reply::Status(Ok(status)),
                            Ok(_) => Reply::Status(Err(remote::Error::Transport)),
                            Err(err) => Reply::Status(Err(sanitize_err(err).await)),
                        }
                    }
                    Action::SetPreviews(enabled) => {
                        if !attest().await {
                            Reply::Status(Err(remote::Error::Transport))
                        } else {
                            match remote::set_previews(&backend, enabled).await {
                                Ok(status) if attest().await => Reply::Status(Ok(status)),
                                Ok(_) => Reply::Status(Err(remote::Error::Transport)),
                                Err(err) => Reply::Status(Err(sanitize_err(err).await)),
                            }
                        }
                    }
                    Action::PairTunnel | Action::PairDirect => {
                        let direct = matches!(action, Action::PairDirect);
                        if !attest().await {
                            Reply::Pairing(Err(remote::Error::Transport))
                        } else {
                            match pairing_origin {
                                Some(origin) => {
                                    let requested_origin = direct.then_some(origin.as_str());
                                    match remote::pairing(&backend, requested_origin, &origin).await
                                    {
                                        Ok(p) if attest().await => Reply::Pairing(Ok((p, direct))),
                                        Ok(_) => Reply::Pairing(Err(remote::Error::Transport)),
                                        Err(err) => Reply::Pairing(Err(sanitize_err(err).await)),
                                    }
                                }
                                None => Reply::Pairing(Err(remote::Error::InvalidResponse)),
                            }
                        }
                    }
                    Action::Revoke(id) => {
                        if !attest().await {
                            Reply::Snapshot(Err(remote::Error::Transport), None)
                        } else {
                            let revoke_err = match remote::revoke(&backend, &id).await {
                                Ok(()) => None,
                                Err(err) => Some(sanitize_err(err).await),
                            };
                            let snap = if attest().await {
                                match snapshot(&backend).await {
                                    Ok(mut read) => {
                                        read.verified = attest().await;
                                        if !read.verified {
                                            read.devices_error = read
                                                .devices_error
                                                .map(|_| remote::Error::Transport);
                                        }
                                        Ok(read)
                                    }
                                    Err(err) => Err(sanitize_err(err).await),
                                }
                            } else {
                                Err(remote::Error::Transport)
                            };
                            Reply::Snapshot(snap, revoke_err)
                        }
                    }
                    Action::Rename(id, name) => {
                        if !attest().await {
                            Reply::Snapshot(Err(remote::Error::Transport), None)
                        } else {
                            let rename_err = match remote::rename_device(&backend, &id, &name).await
                            {
                                Ok(_) => None,
                                Err(err) => Some(sanitize_err(err).await),
                            };
                            let snap = if attest().await {
                                match snapshot(&backend).await {
                                    Ok(mut read) => {
                                        read.verified = attest().await;
                                        if !read.verified {
                                            read.devices_error = read
                                                .devices_error
                                                .map(|_| remote::Error::Transport);
                                        }
                                        Ok(read)
                                    }
                                    Err(err) => Err(sanitize_err(err).await),
                                }
                            } else {
                                Err(remote::Error::Transport)
                            };
                            Reply::Snapshot(snap, rename_err)
                        }
                    }
                }
            };
            let expiry = match &result {
                Reply::Pairing(Ok((value, _))) => Some(value.remaining()),
                Reply::Started(Ok(started)) => Some(started.pairing.remaining()),
                _ => None,
            };
            if out.send(result).await.is_ok() {
                wake();
                if let Some(delay) = expiry {
                    platform::sleep(delay).await;
                    wake();
                }
            }
        });
    }
}
