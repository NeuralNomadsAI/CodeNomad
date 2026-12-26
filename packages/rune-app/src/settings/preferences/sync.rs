use super::{Owner, Preferences};
#[cfg(test)]
use serde_json::Value;
use std::sync::{Arc, atomic::Ordering};

impl Preferences {
    #[cfg(test)]
    pub(in crate::settings) fn apply_mission_config(&mut self, snapshot: Value) {
        self.config.seed_external_snapshot(snapshot);
        self.revision += 1;
        for wake in [&self.main_wake, &self.window_wake].into_iter().flatten() {
            wake();
        }
    }

    pub(in crate::settings) fn invalidate_config_for_missions(&mut self) {
        self.config.invalidate_authoritative();
    }

    pub(in crate::settings) fn invalidate_telegram(&self) {
        self.telegram_dirty.set(true);
        for wake in [&self.window_wake, &self.main_wake].into_iter().flatten() {
            wake();
        }
    }

    pub(in crate::settings) fn take_telegram_dirty(&self) -> bool {
        self.telegram_dirty.replace(false)
    }

    pub(in crate::settings) fn invalidate_discord(&self) {
        self.discord_dirty.set(true);
        for wake in [&self.window_wake, &self.main_wake].into_iter().flatten() {
            wake();
        }
    }

    pub(in crate::settings) fn take_discord_dirty(&self) -> bool {
        self.discord_dirty.replace(false)
    }

    pub(in crate::settings) fn invalidate_slack(&self) {
        self.slack_dirty.set(true);
        for wake in [&self.window_wake, &self.main_wake].into_iter().flatten() {
            wake();
        }
    }

    pub(in crate::settings) fn take_slack_dirty(&self) -> bool {
        self.slack_dirty.replace(false)
    }

    fn apply_mission_effects(
        &mut self,
        effects: crate::settings::missions::ConfigEffects,
    ) -> (bool, bool, bool) {
        if effects.revalidate_transport {
            self.revalidate_transport();
        }
        if effects.invalidate {
            self.invalidate_config_for_missions();
            for wake in [&self.main_wake, &self.window_wake].into_iter().flatten() {
                wake();
            }
        }
        (effects.changed, effects.settled, effects.invalidate)
    }

    fn run_mission_op<R>(
        &mut self,
        op: impl FnOnce(
            &mut crate::settings::missions::Shared,
            &crate::settings::missions::ConfigContext<'_>,
        ) -> R,
    ) -> R {
        let can_retry = self.backend.is_some() && !self.authentication_required;
        let config_loaded = self.config.snapshot.is_some()
            && !self.config.read_failed()
            && !self.transport_lost
            && can_retry;
        let ctx = crate::settings::missions::ConfigContext {
            backend: self.backend.as_ref(),
            config_loaded,
            config_refreshing: self.config.read_refreshing(),
            config_busy: self.config.busy_for_external_write(),
            config_snapshot: self.config.snapshot.as_ref(),
            prefs_authority: self.authority.clone(),
            doc_epoch: self.config.write_authority(),
            transport_lost: self.transport_lost,
            can_retry,
        };
        op(&mut self.missions, &ctx)
    }

    pub(in crate::settings) fn poll_missions_writes(&mut self, wake: &rune::Waker) -> bool {
        let effects = self.run_mission_op(|missions, ctx| missions.poll_writes(ctx, false, wake));
        self.apply_mission_effects(effects).0
    }

    pub(in crate::settings) fn start_mission_defaults_reload(&mut self, _wake: &rune::Waker) {
        let effects = self.run_mission_op(|missions, ctx| missions.start_defaults_reload(ctx));
        self.apply_mission_effects(effects);
    }

    pub(in crate::settings) fn toggle_mission_delete_sessions(
        &mut self,
        next: bool,
        wake: &rune::Waker,
    ) {
        let _ =
            self.run_mission_op(|missions, ctx| missions.toggle_delete_sessions(ctx, next, wake));
    }

    pub(in crate::settings) fn start_mission_library_reload(&mut self, _wake: &rune::Waker) {
        let effects = self.run_mission_op(|missions, ctx| missions.start_library_reload(ctx));
        self.apply_mission_effects(effects);
    }

    pub(in crate::settings) fn start_mission_model_remove(
        &mut self,
        id: &str,
        owner: &str,
        expected: codenomad_client::settings::missions::MissionPreferenceExpectation,
        wake: &rune::Waker,
    ) {
        let _ = self.run_mission_op(|missions, ctx| {
            missions.start_model_remove(ctx, id, owner, expected, wake)
        });
    }

    pub(in crate::settings) fn start_mission_models_reset(
        &mut self,
        owner: &str,
        expected: codenomad_client::settings::missions::MissionPreferenceExpectation,
        wake: &rune::Waker,
    ) {
        let _ = self.run_mission_op(|missions, ctx| {
            missions.start_models_reset(ctx, owner, expected, wake)
        });
    }

    fn apply_speech_effects(
        &mut self,
        effects: crate::settings::speech::ServerEffects,
    ) -> (bool, bool) {
        if let Some((snapshot, guard)) = effects.applied {
            let expected_seq = guard.map(|(seq, _, _)| seq);
            let expected_pub = guard.map(|(_, pub_seq, _)| pub_seq);
            let rev_stale = guard.is_some_and(|(_, _, rev)| {
                self.backend
                    .as_ref()
                    .is_some_and(|b| b.client.preferences_revision(Owner::Server) != rev)
            });
            if rev_stale {
                self.server.invalidate();
            } else {
                let _ = self
                    .server
                    .apply_external_snapshot(snapshot, expected_seq, expected_pub);
            }
        }
        if effects.capabilities_changed {
            self.bump_voice_capabilities_change_epoch();
        }
        if effects.invalidate {
            self.server.invalidate();
        }
        if effects.changed {
            self.revision += 1;
        }
        (effects.changed, effects.settled)
    }

    fn run_speech_op<R>(
        &mut self,
        op: impl FnOnce(
            &mut crate::settings::speech::Shared,
            &crate::settings::speech::ServerContext<'_>,
        ) -> R,
    ) -> R {
        let can_retry = self.backend.is_some() && !self.authentication_required;
        let server_ready = self.speech_server_ready();
        let server_guard = self.backend.as_ref().map(|b| {
            (
                self.server.invalidation_seq(),
                self.server.publish_seq(),
                b.client.preferences_revision(Owner::Server),
            )
        });
        let ctx = crate::settings::speech::ServerContext {
            backend: self.backend.as_ref(),
            server_ready,
            server_guard,
            invalidation_guard: self.server.invalidation_seq_guard(),
            write_authority: self.server.write_authority(),
            transport_lost: self.transport_lost,
            can_retry,
        };
        op(&mut self.speech, &ctx)
    }

    pub(in crate::settings) fn poll_speech_writes(&mut self) -> bool {
        let effects = self.run_speech_op(|speech, ctx| speech.poll(ctx));
        self.apply_speech_effects(effects).0
    }

    pub(in crate::settings) fn start_speech_save(
        &mut self,
        patch: serde_json::Value,
        wake: &rune::Waker,
    ) -> bool {
        let started = self.run_speech_op(|speech, ctx| speech.start_save(ctx, patch, wake));
        if started {
            self.revision += 1;
        }
        started
    }

    pub fn poll(&mut self) -> bool {
        let disconnected = self.observe_transport_drops() | self.take_invalidations();
        let polled = self.poll_documents();
        disconnected | polled
    }

    pub(super) fn take_invalidations(&mut self) -> bool {
        let mut disconnected = false;
        if let Some(stream) = &self.stream {
            if stream.take_disconnected() {
                self.revoke_send_authority();
                self.config.mark_transport_lost();
                self.state.mark_transport_lost();
                self.server.mark_transport_lost();
                self.missions.on_transport_lost();
                disconnected = true;
                if !self.transport_lost {
                    self.transport_lost = true;
                    self.revision += 1;
                }
            }
            let (config, state) = stream.take();
            if config {
                self.config.invalidate_from_sse();
            }
            let server = stream.take_server_changed();
            if state {
                self.state.invalidate_from_sse();
            }
            if stream.take_memory_changed() {
                self.memory.invalidate();
            }
            if stream.take_device_requests_changed() {
                self.device_approval.invalidate();
            }
            if stream.take_telegram_status_updated() {
                self.invalidate_telegram();
            }
            if stream.take_discord_status_updated() {
                self.invalidate_discord();
            }
            if stream.take_slack_status_updated() {
                self.invalidate_slack();
            }
            let (direct_full, direct_threads) = stream.take_direct_updates();
            let (sidecars_reconnect, sidecar_events) = stream.take_sidecars();
            if let Some(source) = self.stream_backend.clone() {
                self.merge_direct_updates(&source, direct_full, direct_threads);
            }
            if server {
                self.invalidate_from_sse(Owner::Server);
            } else if config && self.server_active() {
                self.server.invalidate_from_sse();
            }
            let mut sidecars_changed = false;
            for event in sidecar_events {
                if let Some(owner) = &self.backend {
                    self.sidecar_preview_events
                        .push((owner.clone(), event.clone()));
                }
                sidecars_changed |= self.sidecars.apply_event(event);
            }
            if sidecars_reconnect
                && (self.show_sidecars
                    || self.sidecars.loaded()
                    || self.sidecars.loading()
                    || self.sidecars.parked())
            {
                let backend = self.sidecars_backend().cloned();
                let wake = self.window_wake.clone().or_else(|| self.main_wake.clone());
                sidecars_changed |=
                    self.sidecars
                        .ensure_loaded(backend.as_ref(), wake.as_ref(), true);
            }
            if sidecars_changed {
                self.revision += 1;
            }
            if sidecars_reconnect && self.transport_lost {
                self.revalidate_transport();
            }
            // The host watch may belong to a different server than the captured project.
            if config
                && let (Some(source), Some(target)) = (&self.stream_backend, &self.provider_target)
                && source.client.same_connection(&target.backend().client)
            {
                self.invalidate_visibility();
            }
        }
        if disconnected {
            for wake in [&self.main_wake, &self.window_wake].into_iter().flatten() {
                wake();
            }
        }
        disconnected
    }

    fn poll_documents(&mut self) -> bool {
        let (changed, dropped, _) = self.poll_documents_inner(true);
        changed | dropped
    }

    pub(super) fn poll_documents_inner(&mut self, revalidate_idle: bool) -> (bool, bool, bool) {
        let install = self.opencode_install.poll() | self.poll_destinations();
        let sidecars_polled =
            self.sidecars.poll(self.backend.as_ref()) | self.poll_detached_sidecar_write();
        if sidecars_polled {
            self.revision += 1;
        }
        let install = install | sidecars_polled;
        let memory_verified = !self.authentication_required
            && !self.transport_lost
            && self
                .backend
                .as_ref()
                .is_some_and(crate::settings::ServerOwner::backend_verified);
        let memory_writes = self
            .memory
            .poll_pending_writes(self.authority.load(Ordering::SeqCst), memory_verified);
        if self.authentication_required {
            if memory_writes {
                self.revision += 1;
            }
            return (install | memory_writes, false, false);
        }
        let Some(backend) = self.backend.clone() else {
            if memory_writes {
                self.revision += 1;
            }
            return (install | memory_writes, false, false);
        };
        let active_client_ids = self.active_client_ids(&backend);
        let seen_drops = self.seen_drops_sum(&active_client_ids);
        let (main, window) = (self.main_wake.clone(), self.window_wake.clone());
        #[cfg(not(target_arch = "wasm32"))]
        let (poll_config, poll_state, poll_server) = (
            revalidate_idle
                || self.config.has_unconfirmed()
                || self.missions.needs_config_revalidation(),
            revalidate_idle || self.state.has_unconfirmed(),
            (self.server_active() && revalidate_idle)
                || self.server.has_unconfirmed()
                || self.speech.needs_reconciliation(),
        );
        #[cfg(target_arch = "wasm32")]
        let (poll_config, poll_state, poll_server) = (
            true,
            true,
            self.server_active() || self.speech.needs_reconciliation(),
        );
        let (mut config_changed, mut config_settled) = if poll_config {
            self.config.poll(
                &backend,
                Owner::Config,
                &active_client_ids,
                seen_drops,
                self.transport_lost,
                self.missions.config_write_in_flight(),
                &main,
                &window,
            )
        } else {
            (false, false)
        };
        if self.transport_lost && self.config.transport_revalidated() {
            self.transport_lost = false;
            if revalidate_idle {
                self.state.retry_revalidation(false);
                if self.server_active() {
                    self.server.retry_revalidation(false);
                }
            }
        }
        let (state_changed, state_settled) = if poll_state {
            self.state.poll(
                &backend,
                Owner::State,
                &active_client_ids,
                seen_drops,
                self.transport_lost,
                false,
                &main,
                &window,
            )
        } else {
            (false, false)
        };
        let (server_changed, server_settled) = if poll_server {
            self.server.poll(
                &backend,
                Owner::Server,
                &active_client_ids,
                seen_drops,
                self.transport_lost,
                false,
                &main,
                &window,
            )
        } else {
            (false, false)
        };
        let (missions_changed, missions_settled, missions_invalidated) = {
            let fallback_wake: rune::Waker;
            let wake = match window.as_ref().or(main.as_ref()) {
                Some(wake) => wake,
                None => {
                    fallback_wake = Arc::new(|| {});
                    &fallback_wake
                }
            };
            let launch_pending_depth = !revalidate_idle || self.provider_target.is_none();
            let effects = self.run_mission_op(|missions, ctx| {
                missions.poll_writes(ctx, launch_pending_depth, wake)
            });
            self.apply_mission_effects(effects)
        };
        if missions_invalidated && poll_config && !self.missions.config_write_in_flight() {
            let (followup_changed, followup_settled) = self.config.poll(
                &backend,
                Owner::Config,
                &active_client_ids,
                seen_drops,
                self.transport_lost,
                false,
                &main,
                &window,
            );
            config_changed |= followup_changed;
            config_settled |= followup_settled;
        }
        let (mut speech_changed, mut speech_settled) = {
            let effects = self.run_speech_op(|speech, ctx| speech.poll(ctx));
            self.apply_speech_effects(effects)
        };
        if self.speech.needs_reconciliation() {
            if let Some(snapshot) = self.server.confirmed().cloned() {
                if self.speech.reconcile_snapshot(&snapshot) {
                    self.bump_voice_capabilities_change_epoch();
                    speech_changed = true;
                }
                speech_settled = true;
            } else if self.server.read_failed() {
                self.speech.note_readback_failed();
                speech_settled = true;
            }
        }
        let changed = config_changed
            | state_changed
            | server_changed
            | missions_changed
            | speech_changed
            | memory_writes
            | self.memory.poll(
                &backend,
                self.transport_lost,
                &self.authority,
                &main,
                &window,
            )
            | self.memory.poll_review(
                &backend,
                self.server_choices.project(&self.provider_target),
                self.transport_lost,
                &self.authority,
                &main,
                &window,
            )
            | install;
        let settled =
            config_settled | state_settled | server_settled | missions_settled | speech_settled;
        let dropped_mid_poll = self.observe_transport_drops();
        if changed {
            self.revision += 1;
        }
        (changed, dropped_mid_poll, settled)
    }
}

#[test]
fn visibility_watch_invalidates_only_the_host_connection() {
    use crate::{
        files::test_http::{Http, wait},
        platform,
        settings::providers::Target,
    };

    platform::block_on(async {
        let host = Http::new().await;
        let remote = Http::new().await;
        let mut prefs = Preferences::default();
        prefs.backend = Some(host.backend.clone());
        prefs.provider_target = Some(Target::fixture(remote.backend, "owned", None));
        let (tx, rx) = codenomad_client::bounded(1);
        let wake: rune::Waker = Arc::new(move || {
            let _ = tx.try_send(());
        });
        prefs.watch(&wake);
        let mut stream = host.accept().await;
        assert!(stream.header.starts_with("GET /api/events?"));
        stream
            .send_open(
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n",
                b"",
            )
            .await;
        wait(rx.recv()).await.unwrap();
        prefs.take_invalidations();
        assert!(prefs.visibility_invalidated.is_none());

        prefs.provider_target = Some(Target::fixture(host.backend.clone(), "owned", None));
        stream
            .send_open(
                "data: {\"type\":\"storage.configChanged\",\"owner\":\"ui\",\"value\":{}}\n\n",
                b"",
            )
            .await;
        wait(rx.recv()).await.unwrap();
        prefs.take_invalidations();
        assert_eq!(prefs.visibility_invalidated, Some(host.backend.client_id));
    });
}
