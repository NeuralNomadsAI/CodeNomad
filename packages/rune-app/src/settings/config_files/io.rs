use super::{Editor, PendingDraft, Read, ReadKind, Stamp, Uncertainty, WriteOutcome};
use crate::{
    backend::Backend,
    platform,
    settings::{Preferences, ServerOwner},
};
use codenomad_client::{bounded, settings::config_files as api};
use rune::Waker;
use std::sync::atomic::Ordering;

impl Editor {
    pub(super) fn start_read(
        &mut self,
        prefs: &Preferences,
        backend: &Backend,
        stamp: Stamp,
        wake: &Waker,
        kind: ReadKind,
    ) {
        let (cancel, cancelled) = bounded(1);
        let (out, reply) = bounded(1);
        self.read = Some((stamp, cancel, reply));
        let (backend, wake) = (backend.clone(), wake.clone());
        let expected_server = self
            .owner
            .as_ref()
            .and_then(|o| o.server().map(str::to_owned));
        let prefs_auth = prefs.authority_handle();
        let (prefs_gen, prepared_gen, prepared_stream_epoch) = stamp;
        let editor_auth = self.authority.clone();
        let editor_gen = editor_auth.load(Ordering::SeqCst);
        platform::spawn(async move {
            let still_ok = || {
                prefs_auth.load(Ordering::SeqCst) == prefs_gen
                    && editor_auth.load(Ordering::SeqCst) == editor_gen
                    && backend.client.drop_generation() == prepared_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let read = async {
                if !still_ok() {
                    return Read::Unverified;
                }
                let failed = |kind: &ReadKind| match kind {
                    ReadKind::List => Read::List(None),
                    ReadKind::Content(index, _) => Read::Content(*index, None),
                    ReadKind::Verify(index, _) => Read::Verify(*index, None),
                };
                if backend.client.tracks_server_attestation()
                    && backend.attest_server().await.is_err()
                {
                    return if still_ok() {
                        failed(&kind)
                    } else {
                        Read::Unverified
                    };
                }
                if !still_ok() {
                    return Read::Unverified;
                }
                let result = match &kind {
                    ReadKind::List => Read::List(api::list(&backend).await.ok()),
                    ReadKind::Content(index, id) => {
                        Read::Content(*index, api::read(&backend, id).await.ok())
                    }
                    ReadKind::Verify(index, id) => {
                        Read::Verify(*index, api::read(&backend, id).await.ok())
                    }
                };
                if !still_ok() {
                    return Read::Unverified;
                }
                if backend.client.tracks_server_attestation()
                    && backend.attest_server().await.is_err()
                {
                    return if still_ok() {
                        failed(&kind)
                    } else {
                        Read::Unverified
                    };
                }
                if !still_ok() {
                    Read::Unverified
                } else {
                    result
                }
            };
            if let Some(result) = platform::reads::cancellable(&cancelled, read).await
                && out.try_send(result).is_ok()
            {
                wake();
            }
        });
    }

    pub(super) fn save(&mut self, prefs: &Preferences) {
        if !self.can_write(prefs) {
            return;
        }
        let Some(backend) = self.active_backend(prefs) else {
            return;
        };
        let version = self.version.clone();
        let Some(file) = self
            .active
            .and_then(|index| self.files.as_ref()?.get(index))
        else {
            return;
        };
        let Some(wake) = prefs.window_wake.as_ref().or(prefs.main_wake.as_ref()) else {
            return;
        };
        if self.busy() || self.read.is_some() || !self.dirty() || self.too_large_to_save() {
            return;
        }
        let (out, inbox) = bounded(1);
        let (backend, wake, id, draft) = (
            backend.clone(),
            wake.clone(),
            file.id.clone(),
            self.draft.text.clone(),
        );
        let expected_server = self
            .owner
            .as_ref()
            .and_then(|o| o.server().map(str::to_owned));
        let prepared_gen = backend.client.drop_generation();
        let prepared_stream_epoch = backend.client.stream_drop_epoch();
        let prefs_auth = prefs.authority_handle();
        let prefs_gen = prefs_auth.load(Ordering::SeqCst);
        let editor_auth = self.authority.clone();
        let editor_gen = editor_auth.load(Ordering::SeqCst);
        let payload = if self.crlf {
            draft.replace('\n', "\r\n")
        } else {
            draft.clone()
        };
        let payload = PendingDraft {
            path: self.resolved_path.clone(),
            contents: payload,
        };
        self.write = Some((id.clone(), payload.clone(), inbox));
        self.notice = None;
        self.saved_notice = false;
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            let same_server = || {
                backend.client.drop_generation() == prepared_gen
                    && ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let still_authorized = || {
                prefs_auth.load(Ordering::SeqCst) == prefs_gen
                    && editor_auth.load(Ordering::SeqCst) == editor_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && same_server()
            };
            #[cfg(mobile)]
            let marker_ok = if still_authorized() {
                crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_ok()
            } else {
                false
            };
            #[cfg(not(mobile))]
            let marker_ok = true;
            // Re-attest live HTTP routing right before sending the draft when attestation is
            // tracked; the server HTTP route has no server-id precondition header, so a fresh
            // /api/meta check on the same client prevents sending to a foreign profile even if
            // SSE remained attached to the old host.
            let verified = if !marker_ok || !still_authorized() {
                false
            } else if backend.client.tracks_server_attestation() {
                backend.attest_server().await.is_ok() && still_authorized()
            } else {
                true
            };
            let outcome = if !verified || !still_authorized() {
                WriteOutcome::Refused
            } else {
                match api::save(&backend, &id, &payload.contents, version.as_deref()).await {
                    Ok(version) => {
                        let attested = same_server()
                            && (!backend.client.tracks_server_attestation()
                                || backend.attest_server().await.is_ok())
                            && same_server();
                        if attested {
                            WriteOutcome::Saved(draft, version)
                        } else {
                            WriteOutcome::Uncertain(Uncertainty::Unknown)
                        }
                    }
                    Err(err) => {
                        if api::is_conflict(err.as_ref()) {
                            WriteOutcome::Conflict
                        } else if err.is::<api::PartialWrite>() {
                            WriteOutcome::Uncertain(Uncertainty::PartialWrite)
                        } else if api::is_definitive_refusal(err.as_ref()) {
                            WriteOutcome::Refused
                        } else if still_authorized()
                            && (!backend.client.tracks_server_attestation()
                                || backend.attest_server().await.is_ok())
                            && still_authorized()
                        {
                            match api::read(&backend, &id).await {
                                Ok(content) => {
                                    let post_ok = still_authorized()
                                        && (!backend.client.tracks_server_attestation()
                                            || backend.attest_server().await.is_ok())
                                        && still_authorized();
                                    if post_ok && !payload.same_file(&content) {
                                        WriteOutcome::Uncertain(Uncertainty::Conflict)
                                    } else if post_ok && payload.confirmed_by(&content) {
                                        WriteOutcome::Saved(draft, content.version)
                                    } else {
                                        WriteOutcome::Uncertain(Uncertainty::Unknown)
                                    }
                                }
                                Err(_) => WriteOutcome::Uncertain(Uncertainty::Unknown),
                            }
                        } else {
                            WriteOutcome::Uncertain(Uncertainty::Unknown)
                        }
                    }
                }
            };
            if out.try_send(outcome).is_ok() {
                wake();
            }
        });
    }
}
