use super::{
    Edit, EntryWriteOutcome, Fields, Key, Review, TidyState, UNAVAILABLE, UnconfirmedEntryWrite,
    location_stamp, parse_entry_times,
};
use crate::{
    platform,
    settings::{ServerOwner, providers::Target},
};
use codenomad_client::{
    TryRecvError,
    backend::Backend,
    bounded,
    settings::memory::{self, Scope},
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

impl Review {
    pub fn poll_write(&mut self) -> bool {
        let Some(reply) = &self.write else {
            return false;
        };
        let outcome = match reply.try_recv() {
            Ok(outcome) => outcome,
            Err(TryRecvError::Closed) => EntryWriteOutcome::Uncertain(UNAVAILABLE),
            Err(TryRecvError::Empty) => return false,
        };
        self.write = None;
        if let Some((edit, submitted)) = self.writing.take() {
            if !matches!(outcome, EntryWriteOutcome::Refused(_)) {
                self.unconfirmed_writes.retain(|u| !u.matches(&edit));
            }
            if matches!(outcome, EntryWriteOutcome::Uncertain(_)) {
                self.unconfirmed_writes.push(UnconfirmedEntryWrite {
                    key: edit.key.clone(),
                    namespace: edit.namespace.clone(),
                    entry_id: edit.entry.id.clone(),
                    prior_revision: edit.entry.revision.clone(),
                    submitted,
                });
            }
            self.write_result = Some((edit, outcome));
        }
        self.invalidate();
        true
    }

    pub fn poll(
        &mut self,
        backend: Option<&Backend>,
        project: Option<&Target>,
        transport_lost: bool,
        prefs_authority: &Arc<AtomicU64>,
        main: &Option<rune::Waker>,
        window: &Option<rune::Waker>,
    ) -> bool {
        let scope = self.scope(project);
        if backend.is_some() && project.is_some() {
            self.scope.get_or_insert(scope);
        }
        let next_key = backend
            .filter(|_| scope == Scope::Global || project.is_some())
            .map(|backend| Key {
                owner: ServerOwner::from_backend(backend),
                scope,
                context: project.map(|target| {
                    let (workspace, session) = target.location();
                    (workspace.to_owned(), session.map(str::to_owned))
                }),
            });
        let target_offline = scope == Scope::Project && !project.is_some_and(Target::online);
        let was_unverified = self.unverified;
        self.unverified = transport_lost
            || target_offline
            || backend.is_some_and(|b| !ServerOwner::backend_verified(b));
        let mut changed =
            (was_unverified != self.unverified) | self.seen.poll(window.as_ref().or(main.as_ref()));
        let location = backend.and(project).map(location_stamp);
        let moved = std::mem::replace(&mut self.location, location) != location;
        match (&mut self.key, next_key) {
            (Some(current), Some(next)) if current.same_target(&next) => {
                if let Some(backend) = backend
                    && (current.owner.adopt_same_server(backend) || moved)
                {
                    // Keep the draft read-only until the new connection or Location is verified.
                    self.authority.fetch_add(1, Ordering::SeqCst);
                    self.epoch = self.epoch.wrapping_add(1);
                    self.cleanup_token.fetch_add(1, Ordering::SeqCst);
                    self.flight = None;
                    self.failed = None;
                    if let Some((edit, _, _)) = self.pending.take() {
                        self.write_result = Some((edit, EntryWriteOutcome::Refused(UNAVAILABLE)));
                    }
                    self.tidy = None;
                    self.cleanup = None;
                    self.mark_active_tidy_interrupted();
                    self.invalidate();
                    changed = true;
                }
            }
            (None, None) => {}
            (_, next) => {
                let switching_owner = self
                    .key
                    .as_ref()
                    .zip(next.as_ref())
                    .is_some_and(|(old, new)| !old.owner.same_server(&new.owner));
                if switching_owner {
                    self.revoke_authority();
                    self.tidy_state = [TidyState::Idle; 2];
                    self.unconfirmed_writes.clear();
                }
                self.suspend();
                self.key = next;
                self.invalidate();
                changed = true;
            }
        }
        if self.poll_write() {
            changed = true;
        }
        let current_auth = prefs_authority.load(Ordering::SeqCst);
        if let Some((_, _, admitted_gen)) = &self.pending
            && *admitted_gen != current_auth
        {
            if let Some((edit, _, _)) = self.pending.take() {
                self.write_result = Some((edit, EntryWriteOutcome::Refused(UNAVAILABLE)));
                changed = true;
            }
        }
        if self.write.is_some() {
            return changed;
        }
        let (Some(key), Some(backend)) = (&self.key, backend) else {
            return changed;
        };
        // Never publish or start list reads or cleanup while transport, target, or attestation is
        // unverified: keep the last attested snapshot so open drafts stay visible read-only.
        if self.unverified {
            if let Some((edit, _, _)) = self.pending.take() {
                self.write_result = Some((edit, EntryWriteOutcome::Refused(UNAVAILABLE)));
                changed = true;
            }
            if self.flight.take().is_some() {
                self.invalidate();
                changed = true;
            }
            if self.tidy.take().is_some() || self.cleanup.take().is_some() {
                self.epoch = self.epoch.wrapping_add(1);
                self.cleanup_token.fetch_add(1, Ordering::SeqCst);
                self.mark_active_tidy_interrupted();
                changed = true;
            } else if !was_unverified {
                self.cleanup_token.fetch_add(1, Ordering::SeqCst);
                self.mark_active_tidy_interrupted();
            }
            if !was_unverified {
                self.invalidate();
            }
            return changed;
        }
        let current_stamp = (
            current_auth,
            backend.client.drop_generation(),
            backend.client.stream_drop_epoch(),
        );
        if let Some((flight_stamp, _, flight)) = &self.flight {
            if *flight_stamp != current_stamp {
                self.flight = None;
                self.refresh = true;
                changed = true;
            } else {
                let result = match flight.try_recv() {
                    Ok(result) => result,
                    Err(TryRecvError::Closed) => Err(UNAVAILABLE),
                    Err(TryRecvError::Empty) => return changed,
                };
                self.flight = None;
                if ServerOwner::backend_verified(backend) && key.owner.same_backend_server(backend)
                {
                    self.failed = result.as_ref().err().copied();
                    if let Ok(list) = result {
                        self.seen
                            .observe(key.owner.seen_key(), &list, self.expanded);
                        self.unconfirmed_writes.retain(|u| {
                            if !u.confirmed_by(key, &list) {
                                return true;
                            }
                            if let Some((edit, result)) = &mut self.write_result
                                && matches!(result, EntryWriteOutcome::Uncertain(_))
                                && u.matches(edit)
                                && u.prior_revision == edit.entry.revision
                            {
                                *result = EntryWriteOutcome::Confirmed;
                            }
                            false
                        });
                        self.entry_times = parse_entry_times(&list);
                        self.snapshot = Some(list);
                    }
                } else {
                    self.unverified = true;
                    self.refresh = true;
                }
                changed = true;
            }
        }
        if !self.refresh
            && self.flight.is_none()
            && let Some((edit, fields, admitted_gen)) = self.pending.take()
        {
            if admitted_gen == prefs_authority.load(Ordering::SeqCst)
                && self.writable(&edit)
                && key.owner.verified_for_write(backend)
            {
                self.start_write(
                    backend,
                    project,
                    prefs_authority,
                    admitted_gen,
                    edit,
                    fields,
                    main,
                    window,
                );
            } else {
                let error = if !self.is_current(&edit) {
                    "settings.memory.error.conflict"
                } else {
                    self.failed.unwrap_or(UNAVAILABLE)
                };
                self.write_result = Some((edit, EntryWriteOutcome::Refused(error)));
            }
            return true;
        }
        if !std::mem::take(&mut self.refresh) {
            return changed;
        }
        let (hold, cancel) = bounded::<()>(1);
        let (out, input) = bounded(1);
        self.flight = Some((current_stamp, hold, input));
        let (backend, key, main, window) =
            (backend.clone(), key.clone(), main.clone(), window.clone());
        let expected_server = key.owner.server().map(str::to_owned);
        let prefs_auth = prefs_authority.clone();
        let (prefs_gen, prepared_gen, prepared_stream_epoch) = current_stamp;
        let review_auth = self.authority.clone();
        let review_gen = review_auth.load(Ordering::SeqCst);
        let project_online = project.is_some_and(Target::online);
        platform::spawn(async move {
            let still_ok = || {
                prefs_auth.load(Ordering::SeqCst) == prefs_gen
                    && review_auth.load(Ordering::SeqCst) == review_gen
                    && backend.client.drop_generation() == prepared_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && ServerOwner::backend_verified(&backend)
                    && expected_server
                        .as_deref()
                        .is_none_or(|id| backend.client.server_identity() == Some(id))
            };
            let context = key
                .context
                .as_ref()
                .filter(|_| project_online)
                .map(|(workspace, session)| (workspace.as_str(), session.as_deref()));
            let read = async {
                if !still_ok() {
                    return Err(UNAVAILABLE);
                }
                if backend.client.tracks_server_attestation()
                    && backend.attest_server().await.is_err()
                {
                    return Err(UNAVAILABLE);
                }
                if !still_ok() {
                    return Err(UNAVAILABLE);
                }
                let result = memory::list(&backend, key.scope, context)
                    .await
                    .map_err(error_key);
                if !still_ok() {
                    return Err(UNAVAILABLE);
                }
                if backend.client.tracks_server_attestation()
                    && backend.attest_server().await.is_err()
                {
                    return Err(UNAVAILABLE);
                }
                if !still_ok() {
                    return Err(UNAVAILABLE);
                }
                result
            };
            let result = platform::reads::cancellable(&cancel, read).await;
            if let Some(result) = result {
                let _ = out.send(result).await;
                for wake in [main, window].into_iter().flatten() {
                    wake();
                }
            }
        });
        true
    }

    fn start_write(
        &mut self,
        backend: &Backend,
        project: Option<&Target>,
        prefs_authority: &Arc<AtomicU64>,
        admitted_gen: u64,
        edit: Edit,
        fields: Option<Fields>,
        main: &Option<rune::Waker>,
        window: &Option<rune::Waker>,
    ) {
        use serde_json::json;
        let directory = self
            .snapshot
            .as_ref()
            .and_then(|list| list.cleanup_directory.clone());
        let location = project
            .filter(|_| edit.key.scope == Scope::Project)
            .zip(self.location)
            .and_then(|(target, (_, revision))| {
                let (workspace, session) = edit.key.context.clone()?;
                Some((
                    target.backend().client.clone(),
                    workspace,
                    session,
                    revision,
                ))
            });
        let entry_id = edit.entry.id.clone();
        let scope = edit.key.scope;
        let mut input =
            json!({"action":"delete", "id":edit.entry.id, "revision":edit.entry.revision});
        let save = fields.is_some();
        if let Some(fields) = &fields {
            input["action"] = json!("save");
            input["content"] =
                json!({"title":fields.title,"type":fields.kind.key(),"text":fields.text});
        }
        let expected_server = edit.key.owner.server().map(str::to_owned);
        let prepared_gen = backend.client.drop_generation();
        let prepared_stream_epoch = backend.client.stream_drop_epoch();
        let prefs_auth = prefs_authority.clone();
        let prefs_gen = admitted_gen;
        let review_auth = self.authority.clone();
        let review_gen = review_auth.load(Ordering::SeqCst);
        let (out, reply) = bounded(1);
        self.write_result = None;
        self.writing = Some((edit, fields));
        self.write = Some(reply);
        let (backend, main, window) = (backend.clone(), main.clone(), window.clone());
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
                    && review_auth.load(Ordering::SeqCst) == review_gen
                    && backend.client.stream_drop_epoch() == prepared_stream_epoch
                    && same_server()
                    && (scope == Scope::Global
                        || location.as_ref().is_some_and(
                            |(client, workspace, session, revision)| {
                                client.location_revision(workspace, session.as_deref()) == *revision
                            },
                        ))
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
            let result = if !verified || !still_authorized() {
                EntryWriteOutcome::Refused(UNAVAILABLE)
            } else {
                let context = location
                    .as_ref()
                    .map(|(_, workspace, _, _)| (workspace.as_str(), directory.as_deref()));
                match memory::operation(&backend, scope, context, input).await {
                    Ok(ack)
                        if (save
                            && ack["id"] == entry_id
                            && ack["revision"].as_str().is_some_and(|r| r.len() == 64))
                            || (!save && ack["deleted"] == true) =>
                    {
                        if same_server()
                            && (!backend.client.tracks_server_attestation()
                                || backend.attest_server().await.is_ok())
                            && same_server()
                        {
                            EntryWriteOutcome::Confirmed
                        } else {
                            EntryWriteOutcome::Uncertain(UNAVAILABLE)
                        }
                    }
                    Ok(_) => EntryWriteOutcome::Uncertain(UNAVAILABLE),
                    Err(err) => {
                        if let Some(refused) = err.downcast_ref::<memory::Refused>() {
                            EntryWriteOutcome::Refused(refused.0)
                        } else {
                            EntryWriteOutcome::Uncertain(UNAVAILABLE)
                        }
                    }
                }
            };
            let _ = out.send(result).await;
            for wake in [main, window].into_iter().flatten() {
                wake();
            }
        });
    }
}

fn error_key(error: codenomad_client::history::Error) -> &'static str {
    error
        .downcast_ref::<memory::Refused>()
        .map_or(UNAVAILABLE, |error| error.0)
}
