use super::{
    DirectAccess, ErrorText, MetaReply, PasswordReply, Preferences, guard::DirectFlightGuard,
    port::port_text,
};
use crate::{backend::Backend, platform};
use codenomad_client::{
    TryRecvError, bounded,
    settings::{
        info::metadata,
        remote::{self, DirectSetting},
        server_admin,
    },
};
use rune::{TextEdit, Waker};

/// Restarts the server and waits for the new one: the old one answers until its work is done.
async fn restart(backend: &Backend) -> Result<(), ErrorText> {
    const FAILED: ErrorText = ErrorText::Key("settings.info.actions.failed");
    let before = metadata(backend).await.map_err(|_| FAILED)?["startId"].clone();
    server_admin::restart(backend)
        .await
        .map_err(|error| match error {
            server_admin::Error::Server(message) => ErrorText::Raw(message),
            _ => FAILED,
        })?;
    let mut lost = false;
    let since = codenomad_client::runtime::Instant::now();
    while since.elapsed() < std::time::Duration::from_secs(120) {
        platform::sleep(std::time::Duration::from_secs(2)).await;
        match metadata(backend).await {
            // A server that reports no `startId` is new once its address went silent.
            Ok(meta) if meta["startId"] != before || (lost && before.is_null()) => return Ok(()),
            answer => lost = answer.is_err(),
        }
    }
    // Silent for good is also what a new HTTPS port does to a client of the old one.
    Err(if lost {
        ErrorText::Key("remoteBrowse.unreachable")
    } else {
        FAILED
    })
}

impl DirectAccess {
    pub fn refresh(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        if self.meta_flight.is_some() || self.mutating(prefs) {
            self.pending_refresh = true;
            return;
        }
        self.pending_refresh = false;
        self.confirm_mode = None;
        self.owner = Some(backend.client_id.clone());
        self.meta_error = None;
        let auth_gen = self.auth_gen;
        let flight_stamp = Self::current_stamp(prefs, backend);
        let expected_server = flight_stamp.1.clone();
        let prepared_gen = flight_stamp.2;
        let prepared_stream_epoch = flight_stamp.3;
        let prefs_auth = prefs.authority_handle();
        let prefs_gen = flight_stamp.4;
        let (cancel, cancelled) = bounded(1);
        let (out, input) = bounded(1);
        self.meta_flight = Some((auth_gen, flight_stamp, cancel, input));
        let (backend, wake) = (backend.clone(), wake.clone());
        platform::spawn(async move {
            let still_ok = || {
                prefs_auth.load(std::sync::atomic::Ordering::SeqCst) == prefs_gen
                    && backend.client.drop_generation() == prepared_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && crate::settings::ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let task = async {
                let pre_ok = still_ok()
                    && (!backend.client.tracks_server_attestation()
                        || backend.attest_server().await.is_ok())
                    && still_ok();
                if !pre_ok {
                    return MetaReply {
                        meta: Err(remote::Error::Transport),
                        auth: Err(remote::Error::Transport),
                        verified: false,
                    };
                }
                let (meta, auth) = remote::direct_access_snapshot(&backend).await;
                let verified = still_ok()
                    && (!backend.client.tracks_server_attestation()
                        || backend.attest_server().await.is_ok())
                    && still_ok();
                MetaReply {
                    meta: if verified {
                        meta
                    } else {
                        Err(remote::Error::Transport)
                    },
                    auth: if verified {
                        auth
                    } else {
                        Err(remote::Error::Transport)
                    },
                    verified,
                }
            };
            let Some(reply) = platform::reads::cancellable(&cancelled, task).await else {
                return;
            };
            if out.send(reply).await.is_ok() {
                wake();
            }
        });
    }

    pub fn poll(&mut self, prefs: &Preferences, backend: Option<&Backend>, wake: &Waker) -> bool {
        let owner = backend.map(|b| b.client_id.as_str());
        if self.owner.as_deref() != owner {
            self.close();
            self.owner = owner.map(str::to_owned);
            if let Some(backend) = backend {
                self.refresh(prefs, backend, wake);
            }
            return true;
        }
        let mut changed = self.address_copy.poll();
        if let Some(backend) = backend
            && self.meta_verified
            && !self.form_matches_backend(prefs, backend)
        {
            self.on_unverified();
            self.refresh(prefs, backend, wake);
            changed = true;
        }
        if self.mode_flight.is_none()
            && self.password_flight.is_none()
            && prefs.take_finished_direct_access_lock(owner)
        {
            self.pending_refresh = true;
            changed = true;
        }
        if let Some((flight_auth_gen, flight_stamp, _, flight)) = &self.meta_flight {
            let flight_auth_gen = *flight_auth_gen;
            match flight.try_recv() {
                Ok(reply) => {
                    let flight_stamp = flight_stamp.clone();
                    self.meta_flight = None;
                    let verified = reply.verified
                        && backend.is_some_and(|b| Self::stamp_matches(prefs, b, &flight_stamp));
                    match reply.meta {
                        Ok(mut meta) if verified => {
                            if let Some(mode) = meta.saved_listening_mode {
                                self.confirmed_mode = Some((flight_stamp, mode));
                            } else {
                                let previous = self.confirmed_mode.take();
                                self.confirmed_mode = previous.filter(|(stamp, _)| {
                                    meta.listening_config_unavailable() && *stamp == flight_stamp
                                });
                            }
                            self.address_qrs.retain(|url, _| {
                                meta.addresses.iter().any(|address| {
                                    address.scope != "loopback" && address.remote_url == *url
                                })
                            });
                            self.meta_verified = true;
                            #[cfg(any(mobile, test))]
                            if flight_auth_gen == self.auth_gen
                                && !meta.listening_config_unavailable()
                                && reply.auth.is_ok()
                                && !self.mutating(prefs)
                            {
                                self.unconfirmed = false;
                                let read = backend.and_then(|b| b.client.server_identity());
                                self.left_unconfirmed.remove(&read.map(str::to_owned));
                            }
                            let shown = self.meta.as_ref().and_then(|m| m.saved_https_port);
                            if meta.listening_config_unavailable() {
                                // An unreadable config keeps the last saved port and the draft.
                                meta.saved_https_port = shown;
                            } else if shown != meta.saved_https_port
                                && self.port.text == port_text(shown)
                            {
                                self.port = TextEdit::new(port_text(meta.saved_https_port));
                            }
                            self.meta = Some(meta);
                            self.meta_server =
                                backend.and_then(|b| b.client.server_identity().map(str::to_owned));
                            self.meta_drop_gen = backend.map(|b| b.client.drop_generation());
                            self.meta_stream_drop_epoch =
                                backend.map(|b| b.client.stream_drop_epoch());
                            self.meta_auth_gen = prefs
                                .authority_handle()
                                .load(std::sync::atomic::Ordering::SeqCst);
                            self.meta_error = None;
                        }
                        Ok(_) => {
                            self.on_unverified();
                            self.meta_error = Some(ErrorText::Key("rune.connect_error"));
                        }
                        Err(err) => {
                            self.on_unverified();
                            self.meta_error = Some(if verified {
                                ErrorText::from_remote(err, "rune.connect_error")
                            } else {
                                ErrorText::Key("rune.connect_error")
                            });
                        }
                    }
                    if flight_auth_gen == self.auth_gen && verified {
                        match reply.auth {
                            Ok(auth) => {
                                self.auth = Some(auth);
                                self.auth_error = None;
                            }
                            Err(err) => {
                                self.auth = None;
                                self.auth_error = Some(ErrorText::from_remote(
                                    err,
                                    "remoteAccess.authStatus.unavailable",
                                ));
                            }
                        }
                    }
                    changed = true;
                }
                Err(TryRecvError::Closed) => {
                    self.on_unverified();
                    self.meta_error = Some(ErrorText::Key("rune.connect_error"));
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some((flight_stamp, flight)) = &self.mode_flight {
            match flight.try_recv() {
                Ok(result) => {
                    let flight_stamp = flight_stamp.clone();
                    self.mode_flight = None;
                    prefs.clear_direct_access_lock();
                    let current =
                        backend.is_some_and(|b| Self::stamp_matches(prefs, b, &flight_stamp));
                    match result {
                        Ok((target, warning)) if current => {
                            #[cfg(any(mobile, test))]
                            {
                                self.unconfirmed = false;
                            }
                            match target {
                                DirectSetting::ListeningMode(mode) => {
                                    if let Some(meta) = &mut self.meta {
                                        meta.saved_listening_mode = Some(mode);
                                    }
                                    self.confirmed_mode = Some((flight_stamp, mode));
                                }
                                DirectSetting::HttpsPort(port) => {
                                    self.port = TextEdit::new(port_text(port));
                                    if let Some(meta) = &mut self.meta {
                                        meta.saved_https_port = port;
                                    }
                                }
                            }
                            self.mode_error = warning.map(ErrorText::Raw);
                        }
                        Ok(_) => {
                            #[cfg(any(mobile, test))]
                            {
                                self.unconfirmed = true;
                            }
                            self.on_unverified();
                            self.mode_error = Some(ErrorText::Key("settings.preferenceSaveFailed"));
                        }
                        Err(err) => {
                            #[cfg(any(mobile, test))]
                            if !current || !matches!(err, remote::Error::Server(_)) {
                                self.unconfirmed = true;
                            }
                            if !current {
                                self.on_unverified();
                            }
                            self.mode_error = Some(if current {
                                ErrorText::from_remote(err, "settings.preferenceSaveFailed")
                            } else {
                                ErrorText::Key("settings.preferenceSaveFailed")
                            });
                        }
                    }
                    changed = true;
                }
                Err(TryRecvError::Closed) => {
                    self.mode_flight = None;
                    #[cfg(any(mobile, test))]
                    {
                        self.unconfirmed = true;
                    }
                    prefs.clear_direct_access_lock();
                    self.mode_error = Some(ErrorText::Key("settings.preferenceSaveFailed"));
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some((flight_stamp, flight)) = &self.password_flight {
            match flight.try_recv() {
                Ok(result) => {
                    let flight_stamp = flight_stamp.clone();
                    self.password_flight = None;
                    prefs.clear_direct_access_lock();
                    let current =
                        backend.is_some_and(|b| Self::stamp_matches(prefs, b, &flight_stamp));
                    match result {
                        PasswordReply::Verified(saved) if current => {
                            #[cfg(any(mobile, test))]
                            {
                                self.unconfirmed = false;
                            }
                            self.auth_gen = self.auth_gen.wrapping_add(1);
                            self.wipe_password_fields();
                            self.password_form_open = false;
                            self.password_error = None;
                            match saved.auth {
                                Ok(auth) => {
                                    self.auth = Some(auth);
                                    self.auth_error = None;
                                }
                                Err(err) => {
                                    self.auth = None;
                                    self.auth_error = Some(ErrorText::from_remote(
                                        err,
                                        "remoteAccess.authStatus.unavailable",
                                    ));
                                }
                            }
                        }
                        PasswordReply::ReauthRequired => {
                            #[cfg(any(mobile, test))]
                            {
                                self.unconfirmed = false;
                            }
                            // Saving the password revoked the calling session cookie as expected;
                            // close the form and wait for an attested new session to report auth
                            // status without replaying POST or surfacing a bogus failure.
                            self.auth_gen = self.auth_gen.wrapping_add(1);
                            self.wipe_password_fields();
                            self.password_form_open = false;
                            self.password_error = None;
                            self.auth_error = None;
                            self.on_unverified();
                        }
                        PasswordReply::Verified(_) => {
                            #[cfg(any(mobile, test))]
                            {
                                self.unconfirmed = true;
                            }
                            self.on_unverified();
                            self.password_error =
                                Some(ErrorText::Key("settings.preferenceSaveFailed"));
                            if let Some(backend) = backend {
                                self.refresh(prefs, backend, wake);
                            }
                        }
                        PasswordReply::Failed(err) => {
                            #[cfg(any(mobile, test))]
                            if !current || !matches!(err, remote::Error::Server(_)) {
                                self.unconfirmed = true;
                            }
                            if !current {
                                self.on_unverified();
                            }
                            self.password_error = Some(if current {
                                ErrorText::from_remote(err, "settings.preferenceSaveFailed")
                            } else {
                                ErrorText::Key("settings.preferenceSaveFailed")
                            });
                            if let Some(backend) = backend {
                                self.refresh(prefs, backend, wake);
                            }
                        }
                    }
                    changed = true;
                }
                Err(TryRecvError::Closed) => {
                    self.password_flight = None;
                    prefs.clear_direct_access_lock();
                    self.password_error = Some(ErrorText::Key("settings.preferenceSaveFailed"));
                    if let Some(backend) = backend {
                        self.refresh(prefs, backend, wake);
                    }
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(flight) = &self.restart_flight
            && let result @ (Ok(_) | Err(TryRecvError::Closed)) = flight.try_recv()
        {
            self.restart_flight = None;
            self.mode_error = result
                .unwrap_or(Err(ErrorText::Key("settings.info.actions.failed")))
                .err();
            self.pending_refresh = true;
            changed = true;
        }
        if self.pending_refresh
            && self.meta_flight.is_none()
            && !self.mutating(prefs)
            && let Some(backend) = backend
        {
            self.refresh(prefs, backend, wake);
            changed = true;
        }
        changed
    }

    pub(super) fn start_setting(
        &mut self,
        prefs: &Preferences,
        backend: &Backend,
        wake: &Waker,
        target: DirectSetting,
    ) {
        if self.mutating(prefs)
            || self.meta_flight.is_some()
            || !self.form_matches_backend(prefs, backend)
            || !self
                .meta
                .as_ref()
                .is_some_and(|m| !m.listening_locked && m.saved_listening_mode.is_some())
        {
            return;
        }
        self.confirm_mode = None;
        self.mode_error = None;
        let flight_stamp = Self::current_stamp(prefs, backend);
        let guard = DirectFlightGuard::new(prefs, backend, &flight_stamp);
        let (out, input) = bounded(1);
        let (lock_tx, lock_rx) = bounded::<()>(1);
        self.mode_flight = Some((flight_stamp, input));
        prefs.set_direct_access_lock(backend.client_id.clone(), lock_rx);
        let wake = wake.clone();
        platform::spawn(async move {
            let result = if guard.prepare().await {
                match remote::set_direct_setting(&guard.backend, target).await {
                    Ok(warning) if guard.attest().await => Ok((target, warning)),
                    Ok(_) => Err(remote::Error::Transport),
                    Err(remote::Error::Server(msg)) if guard.attest().await => {
                        Err(remote::Error::Server(msg))
                    }
                    Err(remote::Error::Server(_)) => Err(remote::Error::Transport),
                    Err(err) => Err(err),
                }
            } else {
                Err(remote::Error::Transport)
            };
            drop(lock_tx);
            let _ = out.send(result).await;
            wake();
        });
    }

    /// Applies the saved mode and port. Settles once the new server answers.
    pub(super) fn start_restart(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        if self.mutating(prefs) || !self.form_matches_backend(prefs, backend) {
            return;
        }
        self.mode_error = None;
        let (out, input) = bounded(1);
        self.restart_flight = Some(input);
        let (backend, wake) = (backend.clone(), wake.clone());
        platform::spawn(async move {
            let result = restart(&backend).await;
            let _ = out.send(result).await;
            wake();
        });
    }

    pub(super) fn submit_password(&mut self, prefs: &Preferences, backend: &Backend, wake: &Waker) {
        if self.mutating(prefs) || !self.form_matches_backend(prefs, backend) {
            return;
        }
        self.password_error = None;
        let next = self.password.text.clone();
        let confirm = self.confirm.text.clone();
        if next.trim().chars().count() < 8 {
            self.password_error = Some(ErrorText::Key("remoteAccess.password.error.tooShort"));
            return;
        }
        if next != confirm {
            self.password_error = Some(ErrorText::Key("remoteAccess.password.error.mismatch"));
            return;
        }
        self.auth_gen = self.auth_gen.wrapping_add(1);
        let flight_stamp = Self::current_stamp(prefs, backend);
        let guard = DirectFlightGuard::new(prefs, backend, &flight_stamp);
        let (out, input) = bounded(1);
        let (lock_tx, lock_rx) = bounded::<()>(1);
        self.password_flight = Some((flight_stamp, input));
        prefs.set_direct_access_lock(backend.client_id.clone(), lock_rx);
        let wake = wake.clone();
        platform::spawn(async move {
            let result = if guard.prepare().await {
                match remote::set_password(&guard.backend, &next).await {
                    Ok(saved) => {
                        let auth_revoked = matches!(&saved.auth, Ok(auth) if !auth.authenticated);
                        if !guard.backend.client.tracks_server_attestation() {
                            if guard.still_ok() {
                                PasswordReply::Verified(saved)
                            } else {
                                PasswordReply::Failed(remote::Error::Transport)
                            }
                        } else {
                            match guard.backend.attest_server().await {
                                Ok(_) if guard.still_ok() => PasswordReply::Verified(saved),
                                Err(err)
                                    if auth_revoked
                                        && codenomad_client::http::is_unauthorized(&err) =>
                                {
                                    PasswordReply::ReauthRequired
                                }
                                _ => PasswordReply::Failed(remote::Error::Transport),
                            }
                        }
                    }
                    Err(remote::Error::Server(msg)) if guard.attest().await => {
                        PasswordReply::Failed(remote::Error::Server(msg))
                    }
                    Err(remote::Error::Server(_)) => {
                        PasswordReply::Failed(remote::Error::Transport)
                    }
                    Err(err) => PasswordReply::Failed(err),
                }
            } else {
                PasswordReply::Failed(remote::Error::Transport)
            };
            drop(lock_tx);
            let _ = out.send(result).await;
            wake();
        });
    }
}
