use super::{LoadState, Panel};
use crate::{backend::Backend, settings::providers::Target};
use std::time::Duration;

fn same_mutation_server(a: &Backend, b: &Backend) -> bool {
    a.base == b.base
        && (a.client.same_connection(&b.client)
            || (a.client.server_identity().is_some()
                && a.client.server_identity() == b.client.server_identity()))
}

impl Panel {
    pub(in crate::settings) fn poll(
        &mut self,
        target: Option<&Target>,
        active: bool,
        wake: &rune::Waker,
        now: f64,
        tx: &mut rune::Tx,
    ) -> bool {
        let Some(target) = target.filter(|_| active) else {
            let changed = self.scope.is_some() || !matches!(self.load, LoadState::Idle);
            if changed {
                self.suspend();
            }
            return changed;
        };
        self.wake = Some(wake.clone());
        let (backend, workspace, session, authority, hint, session_hint, target_online) =
            target.integrations_source();
        let native = target.stats_status();
        let online = target_online && native.is_none_or(|(connected, _)| connected);
        let scope = (
            backend.base.clone(),
            workspace.to_owned(),
            session.map(str::to_owned),
        );
        let new_scope = self.scope.as_ref() != Some(&scope);
        let ws_scope = (backend.base.clone(), workspace.to_owned());
        if new_scope {
            self.suspend();
            self.mutation = self
                .mutation
                .take()
                .filter(|m| m.scope == ws_scope && same_mutation_server(&m.backend, backend));
            self.wake = Some(wake.clone());
            self.scope = Some(scope);
            self.backend = Some(backend.clone());
            self.workspace = Some(workspace.to_owned());
            self.session = session.map(str::to_owned);
            self.authority = authority;
            self.last_hint = hint;
            self.last_session_hint = session_hint;
        }
        let transport = (backend.client_id.clone(), authority, online, native);
        let transport_changed = self.transport.as_ref() != Some(&transport);
        if transport_changed {
            self.transport = Some(transport);
            self.backend = Some(backend.clone());
            self.authority = authority;
            self.online = online;
            self.directory = None;
            self.bindings.clear();
            self.offers.clear();
            self.cancel_reads();
            self.revoke_intents();
            if self
                .mutation
                .as_ref()
                .is_some_and(|m| m.scope != ws_scope || !same_mutation_server(&m.backend, backend))
            {
                self.mutation = None;
            }
            self.epoch = self.epoch.wrapping_add(1);
            if online {
                if matches!(self.load, LoadState::Ready(_)) {
                    self.stale = true;
                }
                self.schedule_read(0.0);
            } else {
                self.due = None;
                self.dirty_while_reading = false;
                if matches!(self.load, LoadState::Ready(_)) {
                    self.stale = true;
                }
            }
        }

        let visible = self.visibility.visible(wake);
        if !visible || !online {
            let lost =
                self.visible || self.read_flight.is_some() || !self.detail_flights.is_empty();
            self.visible = false;
            self.cancel_reads();
            self.revoke_intents();
            self.bindings.clear();
            self.offers.clear();
            self.due = None;
            self.dirty_while_reading = false;
            if matches!(self.load, LoadState::Ready(_)) {
                self.stale = true;
            }
            return new_scope || transport_changed || lost;
        }
        let became_visible = !self.visible;
        if became_visible {
            self.visible = true;
            if matches!(self.load, LoadState::Idle | LoadState::Error) || self.stale {
                self.schedule_read(0.0);
            }
        }

        let mut paint = new_scope || transport_changed || became_visible;
        let ws_changed = self.last_hint != hint;
        let ses_changed = self.last_session_hint != session_hint;
        if ws_changed || ses_changed {
            self.last_hint = hint;
            self.last_session_hint = session_hint;
            if ws_changed {
                self.epoch = self.epoch.wrapping_add(1);
            }
            if ses_changed {
                self.session_epoch = self.session_epoch.wrapping_add(1);
                self.directory = None;
            }
            self.bindings.clear();
            self.offers.clear();
            self.revoke_intents();
            if matches!(self.load, LoadState::Ready(_)) {
                self.stale = true;
            }
            self.schedule_coalesced(now);
            paint = true;
        }

        paint |= self.poll_read(now);
        paint |= self.poll_details();
        paint |= self.poll_attach_probe();
        paint |= self.poll_mutation();

        if let Some(due) = self.due.filter(|_| self.read_flight.is_none()) {
            if due <= now {
                self.due = None;
                self.start_read();
                paint = true;
            } else {
                tx.wake_after(Duration::from_secs_f64(due - now));
            }
        }
        paint
    }
}
