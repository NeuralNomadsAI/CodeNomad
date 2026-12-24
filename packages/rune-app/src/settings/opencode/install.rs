use crate::{backend::Backend, platform};
use codenomad_client::{
    Receiver, Sender, bounded,
    settings::{
        InstallError, LegacyReplacement, OpenCodeStatus, install_opencode_checked, opencode_offer,
        opencode_status,
        servers::{RemoteAdmissionError, relay_error},
    },
};
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

const FAILED: &str = "settings.opencode.setup.actionFailed";

#[derive(Default)]
pub(in crate::settings) struct Install {
    check: Option<Check>,
    write: Option<(String, Receiver<Completion>)>,
    #[cfg(mobile)]
    unconfirmed: bool,
    completion: Option<RecordedCompletion>,
}

struct RecordedCompletion {
    owner: String,
    error: Option<&'static str>,
    status: Option<Diagnostic>,
    relay_failure: Option<RemoteAdmissionError>,
}

struct Check {
    owner: String,
    authority: Arc<AtomicU64>,
    generation: u64,
    drop_generation: u64,
    _cancel: Sender<()>,
    reply: Receiver<std::result::Result<OpenCodeStatus, Option<RemoteAdmissionError>>>,
    expected: Offer,
}

struct Completion {
    error: Option<&'static str>,
    status: Option<OpenCodeStatus>,
    relay_failure: Option<RemoteAdmissionError>,
}

pub(in crate::settings) struct Diagnostic(pub Option<OpenCodeStatus>);

#[derive(PartialEq, Eq)]
struct Offer {
    binary: String,
    current: Option<String>,
    latest: Option<String>,
    shared: bool,
    foreign: bool,
    legacy: Option<LegacyReplacement>,
}

impl Offer {
    fn read(status: &OpenCodeStatus) -> Option<Self> {
        // A failed release lookup never offers an update by itself; a kept offer is checked again.
        if !status.can_upgrade {
            return None;
        }
        Some(Self {
            binary: status.binary_path.clone()?,
            current: status.current.clone(),
            latest: status.latest.clone(),
            shared: status.needs_shared_installation,
            foreign: status.foreign_installation,
            legacy: status.legacy_replacement.clone(),
        })
    }
}

impl Install {
    pub fn offered(status: &OpenCodeStatus) -> bool {
        Offer::read(status).is_some()
    }

    pub fn start(
        &mut self,
        backend: &Backend,
        status: &OpenCodeStatus,
        authority: Arc<AtomicU64>,
        wake: rune::Waker,
    ) {
        if self.busy() {
            return;
        }
        let Some(expected) = Offer::read(status) else {
            return;
        };
        let (out, reply) = bounded(1);
        let (cancel, cancelled) = bounded(1);
        self.completion = None;
        self.check = Some(Check {
            owner: backend.client_id.clone(),
            generation: authority.load(Ordering::SeqCst),
            authority,
            drop_generation: backend.client.drop_generation(),
            _cancel: cancel,
            reply,
            expected,
        });
        let backend = backend.clone();
        let relayed = backend.client.relayed();
        platform::spawn(async move {
            if let Some(result) =
                platform::reads::cancellable(&cancelled, opencode_offer(&backend)).await
            {
                let mapped = result.map_err(|err| relayed.then(|| relay_error(&err)).flatten());
                if out.send(mapped).await.is_ok() {
                    wake();
                }
            }
        });
    }

    pub fn busy(&self) -> bool {
        self.check.is_some() || self.write.is_some()
    }

    #[cfg(mobile)]
    pub fn has_unresolved_write(&self) -> bool {
        self.write.is_some() || self.unconfirmed
    }

    pub fn cancel_check(&mut self) {
        self.check = None;
    }

    pub fn label(&self) -> Option<&'static str> {
        if self.check.is_some() {
            Some("settings.opencode.update.checking")
        } else if self.write.is_some() {
            Some("settings.opencode.update.updating")
        } else {
            None
        }
    }

    pub fn error(&self, backend: Option<&Backend>) -> Option<&'static str> {
        let completion = self.completion.as_ref()?;
        (backend?.client_id == completion.owner)
            .then_some(completion.error)
            .flatten()
    }

    pub fn take_status(&mut self, backend: Option<&Backend>) -> Option<Diagnostic> {
        let completion = self.completion.as_mut()?;
        if backend?.client_id != completion.owner {
            return None;
        }
        completion.status.take()
    }

    pub fn take_relay_failure(
        &mut self,
        backend: Option<&Backend>,
    ) -> Option<RemoteAdmissionError> {
        let completion = self.completion.as_mut()?;
        if backend?.client_id != completion.owner {
            return None;
        }
        completion.relay_failure.take()
    }

    // Only the live OpenCode view may turn a checked offer into a POST.
    pub fn admit(
        &mut self,
        backend: Option<&Backend>,
        main: Option<rune::Waker>,
        window: rune::Waker,
    ) -> bool {
        let Some(check) = &self.check else {
            return false;
        };
        let Some(backend) = backend.filter(|backend| {
            backend.client_id == check.owner
                && check.authority.load(Ordering::SeqCst) == check.generation
        }) else {
            self.cancel_check();
            return true;
        };
        let result = match check.reply.try_recv() {
            Ok(result) => result,
            Err(_) if check.reply.is_closed() => Err(None),
            Err(_) => return false,
        };
        let check = self.check.take().unwrap();
        match result {
            Err(relay_failure) => {
                self.record(
                    backend.client_id.clone(),
                    Completion {
                        error: Some(FAILED),
                        status: None,
                        relay_failure,
                    },
                );
                return true;
            }
            Ok(_) if backend.client.drop_generation() != check.drop_generation => return true,
            Ok(status) if Offer::read(&status).as_ref() != Some(&check.expected) => {
                self.record(
                    backend.client_id.clone(),
                    Completion {
                        error: Some(FAILED),
                        status: Some(status),
                        relay_failure: None,
                    },
                );
                return true;
            }
            Ok(_) => {}
        }
        let (out, input) = bounded(1);
        let backend = backend.clone();
        let relayed = backend.client.relayed();
        let replace_legacy = check.expected.legacy;
        self.write = Some((backend.client_id.clone(), input));
        #[cfg(mobile)]
        let marker_gen = crate::platform::storage::android_startup_generation();
        platform::spawn(async move {
            #[cfg(mobile)]
            let marker_ok =
                crate::platform::storage::persist_unconfirmed_preference_writes(marker_gen)
                    .await
                    .is_ok();
            #[cfg(not(mobile))]
            let marker_ok = true;
            let completion = if !marker_ok
                || check.authority.load(Ordering::SeqCst) != check.generation
                || backend.client.drop_generation() != check.drop_generation
            {
                Completion {
                    error: Some(FAILED),
                    status: None,
                    relay_failure: None,
                }
            } else {
                match install_opencode_checked(&backend, replace_legacy.as_ref()).await {
                    Err(InstallError::Relay(relay)) => Completion {
                        error: Some(FAILED),
                        status: None,
                        relay_failure: Some(relay),
                    },
                    install_result => {
                        let error = match install_result {
                            Ok(()) => None,
                            Err(InstallError::Message(key)) => Some(key),
                            Err(InstallError::Relay(_)) => Some(FAILED),
                        };
                        match opencode_status(&backend, true).await {
                            Ok(status) => Completion {
                                error,
                                status: Some(status),
                                relay_failure: None,
                            },
                            Err(err) => Completion {
                                error,
                                status: None,
                                relay_failure: relayed.then(|| relay_error(&err)).flatten(),
                            },
                        }
                    }
                }
            };
            let _ = out.send(completion).await;
            for wake in main.into_iter().chain([window]) {
                wake();
            }
        });
        true
    }

    pub fn poll(&mut self) -> bool {
        let Some((_, reply)) = &self.write else {
            return false;
        };
        let completion = match reply.try_recv() {
            Ok(completion) => completion,
            Err(_) if reply.is_closed() => Completion {
                error: Some(FAILED),
                status: None,
                relay_failure: None,
            },
            Err(_) => return false,
        };
        let (owner, _) = self.write.take().unwrap();
        #[cfg(mobile)]
        {
            self.unconfirmed = completion.error.is_some()
                && completion.status.is_none()
                && completion.relay_failure.is_none();
        }
        self.record(owner, completion);
        true
    }

    fn record(&mut self, owner: String, completion: Completion) {
        self.completion = Some(RecordedCompletion {
            owner,
            error: completion.error,
            status: Some(Diagnostic(completion.status)),
            relay_failure: completion.relay_failure,
        });
    }
}
