//! Background flight polling, preference updates, and Hex preparation lifecycle.
use super::{
    DeviceEngine, DeviceReply, DeviceSpeech,
    choice::{ChoicePreference, choice_file_path, read_choice_preference, write_choice_preference},
};
use crate::platform::{
    self,
    speech::hex::{
        manifest::default_hex_cache_root as hex_cache_root,
        prepare::{
            HexCapabilitiesState, HexPrepareError, HexPrepareEvent, HexPreparePhase,
            inspect_capabilities,
        },
    },
};
use codenomad_client::bounded;
use rune::Waker;

impl DeviceSpeech {
    pub(in crate::settings::speech) fn refresh(&mut self, wake: &Waker) -> bool {
        if self.reading || self.selecting || self.prepare_phase.is_some() {
            return false;
        }
        self.reading = true;
        let (tx, rx) = bounded(1);
        self.flight = Some(rx);
        let wake = wake.clone();
        platform::spawn(async move {
            platform::speech::probe_engines().await;
            let reply = tokio::task::spawn_blocking(|| {
                let pref = match choice_file_path() {
                    Some(path) => read_choice_preference(&path).map_err(|_| ()),
                    None => Ok(ChoicePreference {
                        engine: Some(DeviceEngine::Api),
                        revision: String::new(),
                    }),
                };
                reconcile_hex_service(pref.as_ref().ok().and_then(|p| p.engine));
                let hex = hex_cache_root()
                    .map(|root| inspect_capabilities(&root))
                    .unwrap_or(HexCapabilitiesState::Unavailable);
                DeviceReply::Loaded { pref, hex }
            })
            .await
            .unwrap_or(DeviceReply::Loaded {
                pref: Err(()),
                hex: HexCapabilitiesState::Unavailable,
            });
            if tx.send(reply).await.is_ok() {
                wake();
            }
        });
        true
    }

    pub(in crate::settings::speech) fn poll(&mut self, wake: &Waker, active: bool) -> bool {
        let mut changed = false;

        if let Some(rx) = &self.flight {
            match rx.try_recv() {
                Ok(DeviceReply::Loaded { pref, hex }) => {
                    self.flight = None;
                    self.reading = false;
                    self.loaded = true;
                    self.hex_ready = matches!(hex, HexCapabilitiesState::Ready);
                    self.hex_state = Some(hex);
                    self.apply_preference(pref.ok());
                    self.sync_route_cache();
                    changed = true;
                }
                Ok(DeviceReply::Selected {
                    engine,
                    result,
                    hex,
                }) => {
                    self.flight = None;
                    self.selecting = false;
                    self.hex_ready = matches!(hex, HexCapabilitiesState::Ready);
                    self.hex_state = Some(hex);
                    match result {
                        Ok(new_revision) => {
                            self.engine = engine;
                            self.revision = new_revision;
                            self.read_failed = false;
                            self.unchosen = false;
                            self.save_failed = false;
                        }
                        Err(refreshed) => {
                            self.apply_preference(refreshed);
                            self.save_failed = true;
                        }
                    }
                    self.sync_route_cache();
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Closed) => {
                    self.flight = None;
                    self.reading = false;
                    self.selecting = false;
                    changed = true;
                }
                Err(codenomad_client::TryRecvError::Empty) => {}
            }
        }

        let mut prepared_now = false;
        let mut settled_now = false;
        if let Some(rx) = &self.prepare_events {
            loop {
                match rx.try_recv() {
                    Ok(event) => {
                        changed = true;
                        match event {
                            HexPrepareEvent::Phase(phase) => {
                                if self.prepare_phase != Some(HexPreparePhase::Stopping)
                                    || phase == HexPreparePhase::Stopping
                                {
                                    self.prepare_phase = Some(phase);
                                }
                            }
                            HexPrepareEvent::Prepared => {
                                self.prepare_phase = None;
                                self.prepare_error = None;
                                self.resume_prepare = false;
                                self.hex_ready = true;
                                self.hex_state = Some(HexCapabilitiesState::Ready);
                                prepared_now = true;
                                settled_now = true;
                                break;
                            }
                            HexPrepareEvent::Cancelled => {
                                self.prepare_phase = None;
                                self.prepare_error = None;
                                self.resume_prepare = true;
                                settled_now = true;
                                break;
                            }
                            HexPrepareEvent::Error(err) => {
                                self.prepare_phase = None;
                                self.prepare_error = Some(err);
                                self.resume_prepare = true;
                                settled_now = true;
                                break;
                            }
                        }
                    }
                    Err(codenomad_client::TryRecvError::Empty) => break,
                    Err(codenomad_client::TryRecvError::Closed) => {
                        if !settled_now {
                            self.prepare_phase = None;
                            self.prepare_error = Some(HexPrepareError::Failed);
                            self.resume_prepare = true;
                            settled_now = true;
                            changed = true;
                        }
                        break;
                    }
                }
            }
        }
        if settled_now {
            self.prepare_cancel = None;
            self.prepare_events = None;
            if prepared_now {
                self.select(DeviceEngine::Hex, wake);
            } else {
                self.refresh(wake);
            }
        }

        if active && !self.loaded && !self.reading && self.flight.is_none() {
            changed |= self.refresh(wake);
        }

        changed
    }

    pub(in crate::settings::speech) fn select(&mut self, engine: DeviceEngine, wake: &Waker) {
        if !self.can_select(engine) {
            return;
        }
        self.save_failed = false;
        self.prepare_error = None;
        let expected_rev = self.revision.clone();
        self.selecting = true;
        let (tx, rx) = bounded(1);
        self.flight = Some(rx);
        let wake = wake.clone();
        platform::spawn(async move {
            let reply = tokio::task::spawn_blocking(move || {
                let result = if let Some(choice_path) = choice_file_path() {
                    match write_choice_preference(&choice_path, engine, &expected_rev) {
                        Ok(rev) => Ok(rev),
                        Err(_) => Err(read_choice_preference(&choice_path).ok()),
                    }
                } else {
                    Ok(expected_rev)
                };
                reconcile_hex_service(effective_selected_engine(engine, &result));
                let hex = hex_cache_root()
                    .map(|root| inspect_capabilities(&root))
                    .unwrap_or(HexCapabilitiesState::Unavailable);
                DeviceReply::Selected {
                    engine,
                    result,
                    hex,
                }
            })
            .await
            .unwrap_or(DeviceReply::Selected {
                engine,
                result: Err(None),
                hex: HexCapabilitiesState::Unavailable,
            });
            if tx.send(reply).await.is_ok() {
                wake();
            }
        });
    }

    pub(in crate::settings::speech) fn start_prepare(&mut self, wake: &Waker) {
        if !self.can_change() {
            return;
        }
        let Some(plan_id) = self.hex_plan().map(|p| p.id.clone()) else {
            return;
        };
        let Some(root) = hex_cache_root() else {
            self.prepare_error = Some(HexPrepareError::Failed);
            return;
        };
        let (cancel_tx, cancel_rx) = bounded(1);
        let (ev_tx, ev_rx) = bounded(32);
        self.prepare_error = None;
        self.save_failed = false;
        self.prepare_phase = Some(HexPreparePhase::Starting);
        self.prepare_cancel = Some(cancel_tx);
        self.prepare_events = Some(ev_rx);
        let wake = wake.clone();
        platform::spawn(async move {
            platform::speech::hex::prepare::prepare(root, plan_id, cancel_rx, ev_tx, wake).await;
        });
    }

    pub(in crate::settings::speech) fn cancel_prepare(&mut self) {
        if self.prepare_phase.is_none() || self.prepare_phase == Some(HexPreparePhase::Stopping) {
            return;
        }
        self.prepare_phase = Some(HexPreparePhase::Stopping);
        if let Some(cancel) = self.prepare_cancel.take() {
            let _ = cancel.try_send(());
            cancel.close();
        }
    }
}

pub(super) fn effective_selected_engine(
    requested: DeviceEngine,
    result: &Result<String, Option<ChoicePreference>>,
) -> Option<DeviceEngine> {
    match result {
        Ok(_) => Some(requested),
        Err(Some(refreshed)) => refreshed.engine,
        Err(None) => None,
    }
}

pub(super) fn reconcile_hex_service_with(
    engine: Option<DeviceEngine>,
    retire: impl FnOnce(),
    keep: impl FnOnce(),
) {
    match engine {
        Some(DeviceEngine::Api | DeviceEngine::System) => retire(),
        Some(DeviceEngine::Hex) => keep(),
        None => {}
    }
}

fn reconcile_hex_service(engine: Option<DeviceEngine>) {
    reconcile_hex_service_with(
        engine,
        platform::speech::hex::retire_service_if_idle,
        platform::speech::hex::cancel_service_retire,
    );
}
