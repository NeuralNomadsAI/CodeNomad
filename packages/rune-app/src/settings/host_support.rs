use super::{Preferences, ServerOwner, responsive::Section};
use crate::platform;
use codenomad_client::{Receiver, Sender, bounded, settings::info::metadata};
use std::sync::atomic::Ordering;

type Stamp = (u64, u64, u64);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct DeferredOpen {
    section: Section,
    binding_epoch: u64,
    owner: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum DeferredOutcome {
    Ready(Section),
    Pending,
    Invalid,
}

impl DeferredOpen {
    pub fn new(prefs: &Preferences, section: Section) -> Option<Self> {
        let owner = prefs.backend.as_ref()?.client_id.clone();
        Some(Self {
            section,
            binding_epoch: prefs.binding_epoch(),
            owner,
        })
    }

    pub fn section(&self) -> Section {
        self.section
    }

    pub fn resolve(
        &self,
        support: &HostSupport,
        prefs: &Preferences,
        can_open: bool,
    ) -> DeferredOutcome {
        if prefs.binding_epoch() != self.binding_epoch
            || !prefs.can_retry()
            || prefs.transport_lost()
            || prefs.backend.as_ref().is_none_or(|backend| {
                backend.client_id != self.owner || !ServerOwner::backend_verified(backend)
            })
        {
            return DeferredOutcome::Invalid;
        }
        if can_open {
            DeferredOutcome::Ready(self.section)
        } else if support.can_defer(prefs, self.section) {
            DeferredOutcome::Pending
        } else {
            DeferredOutcome::Invalid
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Capabilities {
    local: bool,
    sidecars_allowed: bool,
    config_files: bool,
    servers_usable: bool,
    servers_manageable: bool,
    saved_profile_open: bool,
    secret_entry_allowed: bool,
}

#[derive(Default)]
pub(super) struct HostSupport {
    owner: Option<String>,
    stamp: Option<Stamp>,
    flight: Option<(Stamp, Sender<()>, Receiver<Option<Capabilities>>)>,
    capabilities: Capabilities,
    loaded: bool,
    failed: bool,
}

impl HostSupport {
    pub fn retry(&mut self) {
        self.owner = None;
        self.stamp = None;
        self.flight = None;
        self.failed = false;
    }

    fn current_stamp(prefs: &Preferences, backend: &crate::backend::Backend) -> Stamp {
        (
            prefs.authority_handle().load(Ordering::SeqCst),
            backend.client.drop_generation(),
            backend
                .client
                .preferences_revision(codenomad_client::settings::Owner::Server),
        )
    }

    pub fn poll(&mut self, prefs: &Preferences, wake: &rune::Waker, shown: bool) -> bool {
        let backend = prefs.backend.as_ref().filter(|b| {
            shown
                && prefs.can_retry()
                && !prefs.transport_lost()
                && ServerOwner::backend_verified(b)
        });
        let owner = backend.map(|backend| backend.client_id.as_str());
        let stamp = backend.map(|backend| Self::current_stamp(prefs, backend));
        if owner != self.owner.as_deref() || stamp != self.stamp {
            *self = Self::default();
            if let (Some(backend), Some(stamp)) = (backend, stamp) {
                let (cancel, cancelled) = bounded(1);
                let (out, reply) = bounded(1);
                self.owner = Some(backend.client_id.clone());
                self.stamp = Some(stamp);
                self.flight = Some((stamp, cancel, reply));
                let (backend, wake) = (backend.clone(), wake.clone());
                platform::spawn(async move {
                    if let Some(meta) =
                        platform::reads::cancellable(&cancelled, metadata(&backend)).await
                    {
                        let caps = meta.ok().map(|meta| {
                            let local = meta["localRequest"] == true;
                            Capabilities {
                                local,
                                sidecars_allowed: local || meta["sidecarsAllowed"] == true,
                                config_files: meta["capabilities"].as_array().is_some_and(
                                    |items| {
                                        items.iter().any(|capability| capability == "config-files")
                                    },
                                ),
                                servers_usable: meta
                                    .get("serversUsable")
                                    .and_then(serde_json::Value::as_bool)
                                    .unwrap_or(local),
                                servers_manageable: meta
                                    .get("serversManageable")
                                    .and_then(serde_json::Value::as_bool)
                                    .unwrap_or(local),
                                saved_profile_open: meta["capabilities"].as_array().is_some_and(
                                    |items| {
                                        items
                                            .iter()
                                            .any(|capability| capability == "saved-profile-open")
                                    },
                                ),
                                secret_entry_allowed: meta
                                    .get("secretEntryAllowed")
                                    .and_then(serde_json::Value::as_bool)
                                    .unwrap_or(local),
                            }
                        });
                        if out.try_send(caps).is_ok() {
                            wake();
                        }
                    }
                });
            }
            return true;
        }
        if let Some((flight_stamp, _, rx)) = self.flight.as_ref() {
            let flight_stamp = *flight_stamp;
            match rx.try_recv() {
                Ok(Some(capabilities)) if Some(flight_stamp) == stamp => {
                    self.flight = None;
                    self.capabilities = capabilities;
                    self.loaded = true;
                    self.failed = false;
                    return true;
                }
                Ok(Some(_)) => {
                    self.flight = None;
                    return true;
                }
                Ok(None) => {
                    self.flight = None;
                    self.loaded = false;
                    self.failed = true;
                    return true;
                }
                Err(_) if rx.is_closed() => {
                    self.flight = None;
                    self.loaded = false;
                    self.failed = true;
                    return true;
                }
                Err(_) => {}
            }
        }
        false
    }

    fn current(&self, prefs: &Preferences) -> bool {
        prefs.can_retry()
            && !prefs.transport_lost()
            && prefs.backend.as_ref().is_some_and(|backend| {
                ServerOwner::backend_verified(backend)
                    && Some(backend.client_id.as_str()) == self.owner.as_deref()
                    && Some(Self::current_stamp(prefs, backend)) == self.stamp
            })
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub fn local(&self, prefs: &Preferences) -> bool {
        self.current(prefs) && self.loaded && self.capabilities.local
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub fn local_unsupported(&self, prefs: &Preferences) -> bool {
        self.current(prefs) && self.loaded && !self.capabilities.local
    }

    pub fn failed(&self, prefs: &Preferences) -> bool {
        self.current(prefs) && self.failed
    }

    pub fn resolved(&self, prefs: &Preferences) -> bool {
        self.current(prefs) && (self.loaded || self.failed)
    }

    #[cfg(any(target_arch = "wasm32", mobile, test))]
    pub fn local_failed(&self, prefs: &Preferences) -> bool {
        self.failed(prefs)
    }

    pub fn section_unsupported(&self, prefs: &Preferences, section: Section) -> bool {
        match section {
            #[cfg(any(target_arch = "wasm32", mobile, test))]
            Section::Remote | Section::OpenCode => self.local_unsupported(prefs),
            Section::Servers => !prefs.multi_backend() || self.servers_unsupported(prefs),
            Section::ConfigFiles => self.config_files_unsupported(prefs),
            _ => false,
        }
    }

    pub fn can_defer(&self, prefs: &Preferences, section: Section) -> bool {
        let deferrable = match section {
            Section::Servers | Section::ConfigFiles => true,
            #[cfg(any(target_arch = "wasm32", mobile, test))]
            Section::Remote | Section::OpenCode => true,
            _ => false,
        };
        deferrable
            && prefs.can_retry()
            && !prefs.transport_lost()
            && prefs
                .backend
                .as_ref()
                .is_some_and(ServerOwner::backend_verified)
            && !self.resolved(prefs)
            && !self.section_unsupported(prefs, section)
    }

    pub fn is_local(&self, prefs: &Preferences) -> bool {
        self.current(prefs) && self.loaded && self.capabilities.local
    }

    pub fn sidecars_allowed(&self, prefs: &Preferences) -> bool {
        self.current(prefs) && self.loaded && self.capabilities.sidecars_allowed
    }

    pub fn pending(&self, prefs: &Preferences) -> bool {
        self.flight.is_some() && self.current(prefs)
    }

    pub fn config_files(&self, prefs: &Preferences) -> bool {
        self.current(prefs) && self.loaded && self.capabilities.config_files
    }

    pub fn config_files_failed(&self, prefs: &Preferences) -> bool {
        self.failed(prefs)
    }

    pub fn config_files_unsupported(&self, prefs: &Preferences) -> bool {
        self.current(prefs) && self.loaded && !self.capabilities.config_files
    }

    pub fn servers_usable(&self, prefs: &Preferences) -> bool {
        self.current(prefs) && self.loaded && self.capabilities.servers_usable
    }

    pub fn servers_unsupported(&self, prefs: &Preferences) -> bool {
        self.current(prefs) && self.loaded && !self.capabilities.servers_usable
    }

    pub fn servers_manageable(&self, prefs: &Preferences) -> bool {
        self.servers_usable(prefs) && self.capabilities.servers_manageable
    }

    pub fn saved_profile_open(&self, prefs: &Preferences) -> bool {
        self.servers_usable(prefs) && self.capabilities.saved_profile_open
    }

    pub fn secret_entry_allowed(&self, prefs: &Preferences) -> bool {
        self.servers_usable(prefs) && self.capabilities.secret_entry_allowed
    }
}
