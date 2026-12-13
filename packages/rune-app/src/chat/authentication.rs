//! Native direct-launch login recovery. Browser pairing stays in the web platform.
use crate::{State, backend::Backend, platform, strings::t};
use codenomad_client::{Receiver, bounded, transport::Authentication};
use rune::{El, col, edit::TextEdit, text};
use rune_theme_codenomad::{
    Space, TextRole, field_kit,
    layout::{self, Layout, hinted_literal_field},
};

#[derive(Default)]
pub(crate) struct Recovery {
    challenge: Option<Challenge>,
    pub(crate) username: TextEdit,
    pub(crate) password: TextEdit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Target {
    Direct,
    HomeServer,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HomeAuthMode {
    Password,
    #[cfg(not(target_arch = "wasm32"))]
    Pairing,
}

struct Challenge {
    target: Target,
    auth_mode: HomeAuthMode,
    managed: bool,
    dismissed: bool,
    backend: Backend,
    initial_backend: Backend,
    expected_server: Option<String>,
    #[cfg(not(target_arch = "wasm32"))]
    pending_pairing: Option<crate::platform::paired_device::SavedPairing>,
    flight: Option<Receiver<Reply>>,
    required: bool,
    error: Option<&'static str>,
}

enum Reply {
    Required,
    Connected {
        backend: Backend,
        #[cfg(not(target_arch = "wasm32"))]
        pairing: Option<crate::platform::paired_device::SavedPairing>,
    },
    AwaitingAttestation {
        backend: Backend,
        #[cfg(not(target_arch = "wasm32"))]
        pairing: Option<crate::platform::paired_device::SavedPairing>,
    },
    Failed(&'static str),
}

pub(crate) fn expired(
    s: &mut State,
    Authentication {
        backend: expired,
        confirmed,
    }: Authentication,
) {
    if s.screen.launcher().is_some() {
        return;
    }
    let expected_server = expired.client.server_identity().map(str::to_owned);
    if expected_server.is_none() && crate::settings::bound_backend(s).is_some() {
        return;
    }
    s.renew_scope();
    let pin_mismatch = expired.client.tls_pin_mismatch();
    s.direct_authentication = Box::new(Recovery {
        challenge: Some(Challenge {
            target: Target::Direct,
            auth_mode: if pin_mismatch {
                HomeAuthMode::Pairing
            } else {
                HomeAuthMode::Password
            },
            managed: false,
            dismissed: false,
            backend: expired.clone(),
            initial_backend: expired,
            expected_server,
            #[cfg(not(target_arch = "wasm32"))]
            pending_pairing: None,
            flight: None,
            required: confirmed || pin_mismatch,
            error: pin_mismatch.then_some("remoteBrowse.tlsPinMismatch"),
        }),
        username: TextEdit::new("codenomad"),
        password: TextEdit::new(""),
    });
    retry(s);
}

#[cfg(not(target_arch = "wasm32"))]
fn start_managed_renewal_flight(
    challenge: &mut Challenge,
    rx: Receiver<crate::platform::ManagedRenewal>,
    expected_server: Option<String>,
    wake: &rune::Waker,
) {
    let (output, input) = bounded(1);
    challenge.flight = Some(input);
    challenge.error = None;
    let wake = wake.clone();
    platform::spawn(async move {
        let reply = match rx.recv().await {
            Ok(crate::platform::ManagedRenewal::Renewed(backend)) => {
                backend.client.require_attestation();
                attest(backend, expected_server.as_deref(), None).await
            }
            Ok(crate::platform::ManagedRenewal::Transient) => {
                Reply::Failed("authRecovery.unavailable")
            }
            Ok(crate::platform::ManagedRenewal::Denied) | Err(_) => Reply::Required,
        };
        if output.send(reply).await.is_ok() {
            wake();
        }
    });
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn expired_home_server(s: &mut State, expired: Backend) {
    let Some(launcher) = s.screen.launcher() else {
        return;
    };
    if launcher.saved_server.is_none() || active(s) {
        return;
    }
    let Some(expected_server) = expired.client.server_identity().map(str::to_owned) else {
        return;
    };
    let managed_rx = launcher.renew_managed_host();
    let has_managed = managed_rx.is_some();
    let is_paired = expired.client.is_paired_device();
    let pin_mismatch = expired.client.tls_pin_mismatch();
    let auth_mode = if is_paired {
        HomeAuthMode::Pairing
    } else {
        HomeAuthMode::Password
    };
    // Keep home recovery inside Settings until explicitly opened so a prompt for home server A
    // never ambushes the user or disturbs active pickers/dialogs on saved server B.
    let mut challenge = Challenge {
        target: Target::HomeServer,
        auth_mode,
        managed: has_managed,
        dismissed: true,
        backend: expired.clone(),
        initial_backend: expired,
        expected_server: Some(expected_server.clone()),
        pending_pairing: None,
        flight: None,
        required: !has_managed,
        error: (!has_managed && is_paired).then_some(if pin_mismatch {
            "remoteBrowse.tlsPinMismatch"
        } else {
            "remoteBrowse.pairingExpired"
        }),
    };
    if let Some(rx) = managed_rx {
        start_managed_renewal_flight(&mut challenge, rx, Some(expected_server), &s.wake);
    }
    s.direct_authentication = Box::new(Recovery {
        challenge: Some(challenge),
        username: TextEdit::new("codenomad"),
        password: TextEdit::new(""),
    });
}

pub(crate) fn can_reopen_home_server(s: &State) -> bool {
    s.direct_authentication
        .challenge
        .as_ref()
        .is_some_and(|c| c.target == Target::HomeServer && c.dismissed)
}

#[cfg(not(target_arch = "wasm32"))]
fn dismiss_home_recovery(s: &mut State) {
    // Dismiss in-place recovery without disturbing the active saved server or
    // project; abandon any stalled flight, clear typed credentials, any
    // unverified pairing record, and any post-login client so reopening starts fresh.
    s.direct_authentication.username = TextEdit::new("codenomad");
    s.direct_authentication.password = TextEdit::new("");
    if let Some(challenge) = &mut s.direct_authentication.challenge
        && challenge.target == Target::HomeServer
    {
        challenge.flight = None;
        challenge.dismissed = true;
        challenge.error = None;
        challenge.backend = challenge.initial_backend.clone();
        challenge.pending_pairing = None;
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn reopen_home_server(s: &mut State) {
    let managed_rx = s
        .direct_authentication
        .challenge
        .as_ref()
        .filter(|c| c.target == Target::HomeServer && c.managed && c.flight.is_none())
        .and_then(|_| s.screen.launcher().and_then(|l| l.renew_managed_host()));
    let wake = s.wake.clone();
    let Some(challenge) = &mut s.direct_authentication.challenge else {
        return;
    };
    if challenge.target != Target::HomeServer {
        return;
    }
    challenge.dismissed = false;
    challenge.required = true;
    challenge.error = challenge
        .backend
        .client
        .tls_pin_mismatch()
        .then_some("remoteBrowse.tlsPinMismatch");
    s.direct_authentication.username = TextEdit::new("codenomad");
    s.direct_authentication.password = TextEdit::new("");
    if let Some(rx) = managed_rx {
        let expected = challenge.expected_server.clone();
        start_managed_renewal_flight(challenge, rx, expected, &wake);
    } else if challenge.managed && challenge.flight.is_none() {
        challenge.managed = false;
    }
}

// True means this recovery owns Retry; don't send an ordinary conversation retry.
pub(crate) fn retry(s: &mut State) -> bool {
    let Some(challenge) = &mut s.direct_authentication.challenge else {
        return false;
    };
    if challenge.target != Target::Direct {
        return false;
    }
    if challenge.flight.is_none() && !challenge.required {
        request(challenge, &s.wake, None);
    }
    true
}

fn submit(s: &mut State) {
    let Some(challenge) = &mut s.direct_authentication.challenge else {
        return;
    };
    if !challenge.required || challenge.flight.is_some() {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if challenge.auth_mode == HomeAuthMode::Pairing {
        let raw = std::mem::take(&mut s.direct_authentication.password.text);
        s.direct_authentication.password = TextEdit::new("");
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return;
        }
        let expected_origin = challenge.backend.base.trim_end_matches('/');
        let Some(link) = codenomad_client::pairing::parse_pairing_link(trimmed)
            .filter(|link| link.origin.trim_end_matches('/') == expected_origin)
        else {
            challenge.error = Some("remoteBrowse.pairingLinkInvalid");
            return;
        };
        let (output, input) = bounded(1);
        challenge.flight = Some(input);
        challenge.error = None;
        challenge.pending_pairing = None;
        let expected = challenge.expected_server.clone();
        let wake = s.wake.clone();
        platform::spawn(async move {
            let Some(reply) = codenomad_client::runtime::until_closed(
                &output,
                pair_home(link, expected.as_deref()),
            )
            .await
            else {
                return;
            };
            if output.send(reply).await.is_ok() {
                wake();
            }
        });
        return;
    }
    if s.direct_authentication.username.text.is_empty()
        || s.direct_authentication.password.text.is_empty()
    {
        return;
    }
    let password = std::mem::take(&mut s.direct_authentication.password.text);
    s.direct_authentication.password = TextEdit::new("");
    request(
        challenge,
        &s.wake,
        Some((s.direct_authentication.username.text.clone(), password)),
    );
}

#[cfg(not(target_arch = "wasm32"))]
async fn pair_home(link: codenomad_client::pairing::PairingLink, expected: Option<&str>) -> Reply {
    let paired = match Backend::pair(&link).await {
        Ok(paired) => paired,
        Err(error) => return Reply::Failed(crate::launcher::pairing_error_key(error)),
    };
    let saved = crate::platform::paired_device::SavedPairing::new(
        paired.origin.clone(),
        paired.credential().to_owned(),
        paired.tls_pin.clone(),
    );
    attest(paired.backend, expected, saved).await
}

fn request(challenge: &mut Challenge, wake: &rune::Waker, credentials: Option<(String, String)>) {
    let (output, input) = bounded(1);
    challenge.flight = Some(input);
    challenge.error = None;
    let backend = challenge.backend.clone();
    let expected = challenge.expected_server.clone();
    #[cfg(not(target_arch = "wasm32"))]
    let pending_pairing = if credentials.is_none() {
        challenge.pending_pairing.clone()
    } else {
        challenge.pending_pairing = None;
        None
    };
    let wake = wake.clone();
    platform::spawn(async move {
        let Some(reply) = codenomad_client::runtime::until_closed(&output, async {
            match credentials {
                Some((username, password)) => {
                    sign_in(backend, expected.as_deref(), username, password).await
                }
                None => {
                    check(
                        backend,
                        expected.as_deref(),
                        #[cfg(not(target_arch = "wasm32"))]
                        pending_pairing,
                    )
                    .await
                }
            }
        })
        .await
        else {
            return;
        };
        if output.send(reply).await.is_ok() {
            wake();
        }
    });
}

async fn check(
    backend: Backend,
    expected: Option<&str>,
    #[cfg(not(target_arch = "wasm32"))] pending_pairing: Option<
        crate::platform::paired_device::SavedPairing,
    >,
) -> Reply {
    match backend.authentication_status().await {
        Ok(true) => {
            attest(
                backend,
                expected,
                #[cfg(not(target_arch = "wasm32"))]
                pending_pairing,
            )
            .await
        }
        Ok(false) => Reply::Required,
        #[cfg(not(target_arch = "wasm32"))]
        Err(error) if codenomad_client::pairing::is_pin_mismatch(error.as_ref()) => {
            Reply::Failed("remoteBrowse.tlsPinMismatch")
        }
        Err(_) => Reply::Failed("authRecovery.unavailable"),
    }
}

async fn sign_in(
    mut expired: Backend,
    expected: Option<&str>,
    username: String,
    password: String,
) -> Reply {
    let Ok(backend) = Backend::unauthenticated(&expired.base) else {
        return Reply::Failed("authRecovery.unavailable");
    };
    match backend.sign_in(&username, &password).await {
        Ok(()) => {
            expired.client = backend.client;
            attest(
                expired,
                expected,
                #[cfg(not(target_arch = "wasm32"))]
                None,
            )
            .await
        }
        Err(error) if codenomad_client::http::authentication_expired(&error) => {
            Reply::Failed("authRecovery.credentials")
        }
        Err(_) => Reply::Failed("authRecovery.unavailable"),
    }
}

async fn attest(
    mut backend: Backend,
    expected: Option<&str>,
    #[cfg(not(target_arch = "wasm32"))] pairing: Option<
        crate::platform::paired_device::SavedPairing,
    >,
) -> Reply {
    let id = match backend.attest_server().await {
        Ok(id) => id,
        #[cfg(not(target_arch = "wasm32"))]
        Err(error) if codenomad_client::pairing::is_pin_mismatch(error.as_ref()) => {
            return Reply::Failed("remoteBrowse.tlsPinMismatch");
        }
        Err(_) => {
            return Reply::AwaitingAttestation {
                backend,
                #[cfg(not(target_arch = "wasm32"))]
                pairing,
            };
        }
    };
    if expected.is_some_and(|expected| expected != id) {
        return Reply::Failed("authRecovery.unavailable");
    }
    if !backend.session.is_empty() {
        match backend.direct_prompt_directory().await {
            Ok(directory) => backend.session_directory = Some(directory),
            Err(error) if codenomad_client::http::authentication_expired(&error) => {
                return Reply::Required;
            }
            Err(_) => return Reply::Failed("authRecovery.unavailable"),
        }
    }
    let Ok(client) = codenomad_client::http::client_id() else {
        return Reply::Failed("authRecovery.unavailable");
    };
    backend.client_id = client;
    backend.fresh_mode = false;
    Reply::Connected {
        backend,
        #[cfg(not(target_arch = "wasm32"))]
        pairing,
    }
}

pub(crate) fn poll(s: &mut State) -> bool {
    let Some(challenge) = &mut s.direct_authentication.challenge else {
        return false;
    };
    if challenge.target == Target::HomeServer
        && s.screen.launcher().is_none_or(|l| l.saved_server.is_none())
    {
        let expired = challenge.backend.clone();
        s.direct_authentication = Default::default();
        if let Some(l) = s.screen.launcher_mut()
            && l.connection
                .as_ref()
                .is_some_and(|c| c.client.same_connection(&expired.client))
        {
            l.authentication_required = true;
        }
        return true;
    }
    let Some(reply) = challenge
        .flight
        .as_ref()
        .and_then(|flight| flight.try_recv().ok())
    else {
        return false;
    };
    challenge.flight = None;
    let target = challenge.target;
    let expected = challenge.expected_server.clone();
    match reply {
        Reply::Required => {
            challenge.required = true;
            challenge.managed = false;
            #[cfg(not(target_arch = "wasm32"))]
            if challenge.target == Target::HomeServer
                && challenge.auth_mode == HomeAuthMode::Pairing
                && challenge.error.is_none()
            {
                challenge.error = Some("remoteBrowse.pairingExpired");
            }
        }
        Reply::Failed(error) => {
            challenge.error = Some(error);
            if challenge.target == Target::HomeServer {
                challenge.required = true;
            }
        }
        Reply::AwaitingAttestation {
            backend,
            #[cfg(not(target_arch = "wasm32"))]
            pairing,
        } => {
            if !(challenge.target == Target::HomeServer && challenge.dismissed) {
                challenge.backend = backend;
                #[cfg(not(target_arch = "wasm32"))]
                if pairing.is_some() {
                    challenge.pending_pairing = pairing;
                }
            }
            challenge.error = Some("authRecovery.unavailable");
            if challenge.target == Target::HomeServer {
                challenge.required = true;
            }
        }
        Reply::Connected {
            backend,
            #[cfg(not(target_arch = "wasm32"))]
            pairing,
        } => {
            s.direct_authentication = Default::default();
            match target {
                Target::Direct => {
                    s.phase = crate::Phase::Reconnecting;
                    crate::settings::connected(s, &backend);
                    if let Some(agent) = &mut s.agent {
                        agent.reauthenticate(crate::agent::start(backend.clone(), s.wake.clone()));
                    }
                    crate::transport::start_bound(s, backend);
                }
                Target::HomeServer => {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let store_dir = s.screen.launcher().and_then(|l| l.pairing_store_dir());
                        let rebound = s.screen.launcher_mut().is_some_and(|l| {
                            crate::launcher::saved_server::rebind_home_server(
                                l,
                                backend.clone(),
                                expected.as_deref(),
                            )
                        });
                        if rebound {
                            if let Some(saved) = pairing {
                                let _ = crate::platform::paired_device::save(
                                    store_dir.as_deref(),
                                    &saved,
                                );
                            }
                            crate::settings::rebind_home_server(s, &backend);
                        }
                    }
                    #[cfg(target_arch = "wasm32")]
                    let _ = (backend, expected);
                }
            }
        }
    }
    true
}

pub(crate) fn active(s: &State) -> bool {
    s.direct_authentication.challenge.is_some()
}

pub(crate) fn open(s: &State) -> bool {
    s.direct_authentication
        .challenge
        .as_ref()
        .is_some_and(|challenge| challenge.required && !challenge.dismissed)
}

pub(crate) fn dialog(s: &State) -> Option<El> {
    let challenge = s.direct_authentication.challenge.as_ref()?;
    if !challenge.required || challenge.dismissed {
        return None;
    }
    let scope = &s.input_scope;
    let waiting = challenge.flight.is_some();
    let username = &s.direct_authentication.username;
    let password = &s.direct_authentication.password;
    let managed_retry = challenge.target == Target::HomeServer && challenge.managed;
    #[cfg(not(target_arch = "wasm32"))]
    let pairing_mode = challenge.auth_mode == HomeAuthMode::Pairing;
    #[cfg(target_arch = "wasm32")]
    let pairing_mode = false;
    let fields: Vec<El> = if managed_retry {
        Vec::new()
    } else if pairing_mode {
        let pairing_label = t("remoteBrowse.pairingLink");
        vec![
            col()
                .full_width()
                .separate(Space::Xs)
                .child(text(pairing_label).text_role(TextRole::Label))
                .child(
                    hinted_literal_field(password, pairing_label)
                        .label(pairing_label)
                        .disabled(waiting)
                        .secure()
                        .on_edit(crate::screen::edit(
                            scope,
                            crate::screen::Editor::DirectPassword,
                        ))
                        .on_submit(crate::screen::action_tx(scope, |s, _| submit(s)))
                        .build(&field_kit(layout::dark()))
                        .key("direct-recovery-password")
                        .autofocus(),
                ),
        ]
    } else {
        let username_label = t("authRecovery.username");
        let password_label = t("authRecovery.password");
        let account = col()
            .full_width()
            .separate(Space::Xs)
            .child(text(username_label).text_role(TextRole::Label))
            .child(
                hinted_literal_field(username, username_label)
                    .label(username_label)
                    .autofill(rune::Autofill::Username)
                    .disabled(waiting)
                    .on_edit(crate::screen::edit(
                        scope,
                        crate::screen::Editor::DirectUsername,
                    ))
                    .build(&field_kit(layout::dark()))
                    .key("direct-recovery-username"),
            );
        let field = col()
            .full_width()
            .separate(Space::Xs)
            .child(text(password_label).text_role(TextRole::Label))
            .child(
                hinted_literal_field(password, password_label)
                    .label(password_label)
                    .disabled(waiting)
                    .secure()
                    .autofill(rune::Autofill::CurrentPassword)
                    .on_edit(crate::screen::edit(
                        scope,
                        crate::screen::Editor::DirectPassword,
                    ))
                    .on_submit(crate::screen::action_tx(scope, |s, _| submit(s)))
                    .build(&field_kit(layout::dark()))
                    .key("direct-recovery-password")
                    .autofocus(),
            );
        vec![account, field]
    };
    let error = challenge.error.map(|error| {
        rune_theme_codenomad::feedback::inline_error(t(error)).key("direct-recovery-error")
    });
    let mut actions = Vec::new();
    if challenge.target == Target::HomeServer {
        actions.push(
            layout::button(
                t("folderSelection.servers.dialog.cancel"),
                false,
                crate::screen::action(scope, dismiss_home_recovery),
            )
            .key("direct-recovery-cancel"),
        );
    }
    if managed_retry {
        actions.push(
            layout::primary_button(
                t(if waiting {
                    "authRecovery.pending"
                } else {
                    "sessionList.loadError.retry"
                }),
                waiting,
                crate::screen::action(scope, |s| {
                    #[cfg(not(target_arch = "wasm32"))]
                    {
                        let managed_rx = s
                            .direct_authentication
                            .challenge
                            .as_ref()
                            .filter(|c| c.flight.is_none())
                            .and_then(|_| s.screen.launcher().and_then(|l| l.renew_managed_host()));
                        let wake = s.wake.clone();
                        if let Some(challenge) = &mut s.direct_authentication.challenge
                            && challenge.flight.is_none()
                        {
                            if let Some(rx) = managed_rx {
                                let expected = challenge.expected_server.clone();
                                start_managed_renewal_flight(challenge, rx, expected, &wake);
                            } else {
                                challenge.managed = false;
                                request(challenge, &wake, None);
                            }
                        }
                    }
                    #[cfg(target_arch = "wasm32")]
                    let _ = s;
                }),
            )
            .key("direct-recovery-retry"),
        );
    } else {
        let can_submit = if pairing_mode {
            !waiting && !password.text.trim().is_empty()
        } else {
            !waiting && !username.text.is_empty() && !password.text.is_empty()
        };
        let button = layout::primary_button(
            t(if waiting {
                "authRecovery.pending"
            } else {
                "authRecovery.signIn"
            }),
            !can_submit,
            crate::screen::action(scope, submit),
        )
        .key("direct-recovery-sign-in");
        let check = layout::button(
            t("authRecovery.check"),
            waiting,
            crate::screen::action(scope, |s| {
                if let Some(challenge) = &mut s.direct_authentication.challenge
                    && challenge.flight.is_none()
                {
                    request(challenge, &s.wake, None);
                }
            }),
        )
        .key("direct-recovery-check");
        actions.push(check);
        actions.push(button);
    }
    let target_label = (challenge.target == Target::HomeServer)
        .then(|| challenge.backend.base.trim_end_matches('/'))
        .filter(|origin| !origin.is_empty());
    let on_dismiss = (challenge.target == Target::HomeServer)
        .then(|| crate::screen::action(scope, dismiss_home_recovery));
    Some(
        rune_theme_codenomad::settings::authentication_dialog_with_dismiss::<State>(
            t("authRecovery.title"),
            target_label,
            fields,
            error,
            actions,
            on_dismiss,
        ),
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn home_recovery_rejects_malformed_and_wrong_origin_pairing_links() {
        let mut state = crate::init();
        let backend = Backend::unauthenticated("https://home.example.test/").unwrap();
        state.direct_authentication.challenge = Some(Challenge {
            target: Target::HomeServer,
            auth_mode: HomeAuthMode::Pairing,
            managed: false,
            dismissed: false,
            backend: backend.clone(),
            initial_backend: backend,
            expected_server: None,
            pending_pairing: None,
            flight: None,
            required: true,
            error: None,
        });
        for raw in [
            "https://home.example.test/remote-pair#",
            "https://other.example.test/remote-pair#fixture",
        ] {
            state.direct_authentication.password = TextEdit::new(raw);
            submit(&mut state);
            let challenge = state.direct_authentication.challenge.as_ref().unwrap();
            assert_eq!(challenge.error, Some("remoteBrowse.pairingLinkInvalid"));
            assert!(challenge.flight.is_none());
            assert!(state.direct_authentication.password.text.is_empty());
        }
    }
}
