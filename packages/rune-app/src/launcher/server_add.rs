//! Server address and pairing controls in the Browse toolbar.
use crate::{
    State, platform, screen,
    strings::{locale, t},
};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    settings::servers::{
        self, CodeNomadLink, RemoteServerProfile, ServerError, carries_credentials, classify_link,
        link_default_name, new_server_id,
    },
};
use rune::{El, TextEdit, Tx};
use rune_theme_codenomad::{catalogue, launcher as theme, layout};

pub(crate) const INPUT_KEY: &str = "launcher-server-add-input";
pub(crate) const SUBMIT_KEY: &str = "launcher-server-add-submit";
pub(crate) const SKIP_TLS_KEY: &str = "launcher-server-add-skip-tls";

enum FlightOutcome {
    Saved(Option<serde_json::Value>),
    #[cfg(not(target_arch = "wasm32"))]
    ApprovalFailed(codenomad_client::device_approval::Error),
    Failed {
        error: ServerError,
        tls_url: Option<String>,
        server_name: Option<String>,
    },
}

#[derive(Default)]
pub(crate) struct ServerAddState {
    pub input: TextEdit,
    error: Option<&'static str>,
    error_server: Option<String>,
    tls_failed_for: Option<String>,
    skip_tls: bool,
    busy: bool,
    browse_height_hold: Option<f32>,
    flight: Option<(String, Receiver<FlightOutcome>)>,
    #[cfg(not(target_arch = "wasm32"))]
    access_request: super::access_request::AccessRequest,
}

impl ServerAddState {
    #[cfg(test)]
    pub(crate) fn is_busy_for_test(&self) -> bool {
        self.busy || self.flight.is_some()
    }

    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) fn shows_request_code_for_test(&self) -> bool {
        self.access_request.has_code_for_test()
    }

    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    pub(crate) fn shows_device_limit_for_test(&self) -> bool {
        self.access_request.is_full_for_test()
    }

    pub(crate) fn browse_height_hold(&self) -> Option<f32> {
        self.browse_height_hold
    }

    pub(crate) fn hold_browse_height(&mut self, height: f32) {
        if height.is_finite() && height >= 0.0 {
            self.browse_height_hold = Some(height);
        }
    }

    pub(crate) fn release_browse_height(&mut self) {
        self.browse_height_hold = None;
    }

    pub(crate) fn reset(&mut self) {
        self.input = TextEdit::default();
        self.error = None;
        self.error_server = None;
        self.tls_failed_for = None;
        self.skip_tls = false;
        self.busy = false;
        self.browse_height_hold = None;
        self.flight = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.access_request = Default::default();
        }
    }

    fn on_input_changed(&mut self, secret_entry_allowed: bool) {
        self.error = None;
        self.error_server = None;
        let classified = classify_link(self.input.text.trim());
        if matches!(classified, Some(CodeNomadLink::Pairing { .. })) && !secret_entry_allowed {
            self.input = TextEdit::default();
            self.error = Some(ServerError::SecretEntryForbidden.error_key());
            self.tls_failed_for = None;
            self.skip_tls = false;
            return;
        }
        let current_base = classified.map(|link| match link {
            CodeNomadLink::Address { base_url } | CodeNomadLink::Pairing { base_url, .. } => {
                base_url
            }
        });
        if current_base.as_deref() != self.tls_failed_for.as_deref() {
            self.tls_failed_for = None;
            self.skip_tls = false;
        }
    }
}

pub(super) fn secret_entry_allowed(l: &super::Launcher) -> bool {
    super::saved_server::host_version_meta(l).is_some_and(super::VersionMeta::allows_secret_entry)
}

pub(crate) fn poll(s: &mut State) -> bool {
    let (owner, outcome) = {
        let Some(l) = s.screen.launcher_mut() else {
            return false;
        };
        let Some((owner, rx)) = &l.server_add.flight else {
            return false;
        };
        #[cfg(not(target_arch = "wasm32"))]
        let code_changed = l.server_add.access_request.poll();
        #[cfg(target_arch = "wasm32")]
        let code_changed = false;
        match rx.try_recv() {
            Ok(outcome) => {
                let same_host =
                    super::saved_server::host(l).is_some_and(|host| &host.client_id == owner);
                let owner = owner.clone();
                l.server_add.flight = None;
                l.server_add.busy = false;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    l.server_add.access_request = Default::default();
                }
                if !same_host {
                    return true;
                }
                (owner, outcome)
            }
            Err(TryRecvError::Closed) => {
                l.server_add.flight = None;
                l.server_add.busy = false;
                #[cfg(not(target_arch = "wasm32"))]
                {
                    l.server_add.access_request = Default::default();
                }
                return true;
            }
            Err(TryRecvError::Empty) => return code_changed,
        }
    };
    match outcome {
        #[cfg(not(target_arch = "wasm32"))]
        FlightOutcome::ApprovalFailed(error) => {
            if let Some(l) = s.screen.launcher_mut() {
                l.server_add.error = Some(error.message_key());
            }
        }
        FlightOutcome::Saved(snapshot) => {
            if let Some(l) = s.screen.launcher_mut() {
                l.server_add.reset();
            }
            if let Some(snapshot) = snapshot {
                crate::settings::apply_remote_servers_snapshot_for_owner(s, &owner, snapshot);
            } else {
                crate::settings::invalidate_remote_servers_for_owner(s, &owner);
            }
        }
        FlightOutcome::Failed {
            error,
            tls_url,
            server_name,
        } => {
            if error == ServerError::Conflict {
                crate::settings::invalidate_remote_servers_for_owner(s, &owner);
            }
            if let Some(l) = s.screen.launcher_mut() {
                l.server_add.error = Some(error.error_key());
                l.server_add.error_server = server_name;
                l.server_add.tls_failed_for = tls_url;
                if l.server_add.tls_failed_for.is_none() {
                    l.server_add.skip_tls = false;
                }
            }
        }
    }
    true
}

pub(crate) fn submit(s: &mut State, _tx: &mut Tx) {
    add(s, false);
}

#[cfg(not(target_arch = "wasm32"))]
fn request_access(s: &mut State, _: &mut Tx) {
    add(s, true);
}

fn add(s: &mut State, request_access: bool) {
    if !crate::settings::multi_backend(s) {
        return;
    }
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.server_add.busy
        || (l.pending && !l.saved_server_connecting)
        || (l.saved_server.is_none() && l.authentication_required)
        || !super::saved_server::host_version_meta(l)
            .is_some_and(super::VersionMeta::allows_server_add)
    {
        return;
    }
    let value = l.server_add.input.text.trim().to_owned();
    if value.is_empty() {
        return;
    }
    if request_access {
        #[cfg(not(target_arch = "wasm32"))]
        if !secret_entry_allowed(l)
            || codenomad_client::device_approval::https_origin(&value).is_none()
        {
            return;
        }
        #[cfg(target_arch = "wasm32")]
        return;
    }
    l.server_add.error = None;
    l.server_add.error_server = None;
    if carries_credentials(&value) {
        l.server_add.input = TextEdit::default();
        l.server_add.error = Some(ServerError::Credentials.error_key());
        return;
    }
    let Some(link) = classify_link(&value) else {
        l.server_add.error = Some(ServerError::Invalid.error_key());
        return;
    };
    if matches!(link, CodeNomadLink::Pairing { .. }) && !secret_entry_allowed(l) {
        l.server_add.input = TextEdit::default();
        l.server_add.error = Some(ServerError::SecretEntryForbidden.error_key());
        return;
    }
    let Some(backend) = super::saved_server::host(l).cloned() else {
        l.server_add.error = Some(ServerError::Unreachable.error_key());
        return;
    };
    if !crate::settings::ServerOwner::backend_verified(&backend) {
        return;
    }
    let (base_url, pairing_entry, tls_pin) = match link {
        CodeNomadLink::Address { base_url } => (base_url, None, None),
        CodeNomadLink::Pairing {
            base_url,
            entry_url,
            tls_pin,
        } => (base_url, Some(entry_url), tls_pin),
    };
    let skip_tls_verify = !request_access
        && pairing_entry.is_none()
        && l.server_add.tls_failed_for.as_deref() == Some(base_url.as_str())
        && l.server_add.skip_tls;
    if pairing_entry.is_some() {
        l.server_add.input = TextEdit::default();
    }
    let Some(id) = new_server_id() else {
        l.server_add.error = Some(ServerError::Save.error_key());
        return;
    };
    let default_name = link_default_name(&base_url);
    let wake = l.wake.clone();
    #[cfg(not(target_arch = "wasm32"))]
    let code = request_access.then(|| l.server_add.access_request.begin());
    #[cfg(not(target_arch = "wasm32"))]
    let pairing_store = l.pairing_store_dir();
    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    let loopback = l.pairing_loopback_base.clone();
    let owner = backend.client_id.clone();
    let (out, rx) = bounded(1);
    l.server_add.flight = Some((owner, rx));
    l.server_add.busy = true;
    platform::spawn(async move {
        let outcome = async {
            #[cfg(not(target_arch = "wasm32"))]
            let tls_pin = if request_access {
                super::access_request::pin_for_origin(&base_url, pairing_store.as_deref(), None)
            } else {
                tls_pin
            };
            let normalized = if pairing_entry.is_some() {
                base_url.clone()
            } else {
                match servers::probe_with_pin(
                    &backend,
                    &base_url,
                    skip_tls_verify,
                    tls_pin.as_ref(),
                )
                .await
                {
                    Ok(url) => url,
                    Err(error) => {
                        return FlightOutcome::Failed {
                            error,
                            tls_url: (!request_access
                                && error == ServerError::TlsError
                                && pairing_entry.is_none())
                            .then_some(base_url.clone()),
                            server_name: pairing_entry.as_ref().map(|_| default_name.clone()),
                        };
                    }
                }
            };
            #[cfg(not(target_arch = "wasm32"))]
            let pairing_entry = if let Some(code) = code {
                match codenomad_client::runtime::until_closed(
                    &out,
                    super::access_request::saved_link(
                        &normalized,
                        tls_pin.clone(),
                        code,
                        &wake,
                        #[cfg(all(test, feature = "test-support"))]
                        loopback.as_deref(),
                    ),
                )
                .await
                {
                    Some(Ok(link)) => Some(link),
                    Some(Err(error)) => return FlightOutcome::ApprovalFailed(error),
                    None => {
                        return FlightOutcome::ApprovalFailed(
                            codenomad_client::device_approval::Error::Unavailable,
                        );
                    }
                }
            } else {
                pairing_entry
            };
            let profile = RemoteServerProfile {
                id,
                name: default_name,
                base_url: normalized,
                skip_tls_verify,
                tls_pin,
                ssh: None,
                extra: Default::default(),
            };
            let result = if let Some(entry_url) = pairing_entry.as_deref() {
                servers::save_paired_profile_auto_named(&backend, None, &profile, entry_url)
                    .await
                    .map(|()| None)
            } else {
                servers::mutate_profiles(&backend, |profiles| {
                    servers::append_profile(profiles, profile.clone())
                })
                .await
                .map(Some)
            };
            let snapshot = match result {
                Ok(snapshot) => snapshot,
                Err(error) => {
                    return FlightOutcome::Failed {
                        error,
                        tls_url: None,
                        server_name: pairing_entry.is_some().then_some(profile.name),
                    };
                }
            };
            FlightOutcome::Saved(snapshot)
        }
        .await;
        let _ = out.send(outcome).await;
        wake();
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{
        Screen,
        files::test_http::{Http, wait},
        launcher::{Launcher, VersionMeta},
    };
    use serde_json::json;

    #[test]
    fn browse_pairing_stages_a_fresh_id_without_a_profile_patch() {
        platform::block_on(async {
            let http = Http::new().await;
            let address = "https://docs.example.test";
            let link = format!("{address}/remote-pair#fixture");
            let mut state = crate::init();
            let mut launcher = Launcher::fixture();
            launcher.connection = Some(http.backend.clone());
            launcher.version_meta = Some(VersionMeta::fixture_local_servers());
            launcher.server_add.input = TextEdit::new(&link);
            state.screen = Screen::Launcher(Box::new(launcher));
            let mut rt = rune::Runtime::new(
                state,
                |_, _| rune::el(),
                (100.0, 100.0),
                rune::Env::default(),
            );
            rt.update(submit);

            let connect = http.accept().await;
            assert!(connect.header.starts_with("POST /api/remote-servers/srv-"));
            assert!(connect.header.lines().next().unwrap().contains("/connect "));
            assert_eq!(connect.body["pairingLink"], link);
            assert_eq!(connect.body["stagedProfile"]["baseUrl"], address);
            assert!(connect.body["expected"].is_null());
            connect.reply(200, json!({"ok": true})).await;
            let (_, result) = rt
                .state
                .screen
                .launcher_mut()
                .unwrap()
                .server_add
                .flight
                .take()
                .unwrap();
            assert!(matches!(
                wait(result.recv()).await.unwrap(),
                FlightOutcome::Saved(None)
            ));
            http.quiet().await;
        });
    }

    #[test]
    fn browse_add_address_applies_snapshot_immediately_to_browse() {
        platform::block_on(async {
            let http = Http::new().await;
            let address = "https://docs.example.test";
            let mut state = crate::init();
            crate::settings::fixture_config_doc(
                &mut state,
                json!({ "settings": { "multiBackend": true } }),
            );
            crate::settings::fixture_backend(&mut state, http.backend.clone());
            let mut launcher = Launcher::fixture();
            launcher.connection = Some(http.backend.clone());
            launcher.server_id = Some("srv-local".into());
            launcher.version_meta = Some(VersionMeta::fixture_local_servers());
            launcher.server_add.input = TextEdit::new(address);
            state.screen = Screen::Launcher(Box::new(launcher));
            let mut rt = rune::Runtime::new(
                state,
                crate::view,
                (1040.0, 720.0),
                rune::Env::new(false, 1.0),
            );
            rt.update(submit);

            let probe = http.accept().await;
            assert!(probe.header.starts_with("POST /api/remote-servers/probe "));
            probe
                .reply(200, json!({"ok": true, "normalizedUrl": address}))
                .await;

            let read_state = http.accept().await;
            assert!(
                read_state.header.starts_with("GET /api/storage/state/ui"),
                "unexpected state read: {}",
                read_state.header
            );
            read_state.reply(200, json!({"remoteServers": []})).await;

            let patch = http.accept().await;
            assert!(
                patch.header.starts_with("PATCH /api/storage/state/ui "),
                "unexpected state patch: {}",
                patch.header
            );
            let saved_profiles = patch.body["remoteServers"].clone();
            let saved_id = saved_profiles[0]["id"].as_str().unwrap().to_owned();
            let snapshot = json!({"remoteServers": saved_profiles});
            patch.reply(200, snapshot).await;

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            loop {
                let mut changed = false;
                rt.update(|s, _| changed = poll(s));
                if changed {
                    break;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "server_add poll timed out"
                );
                platform::sleep(std::time::Duration::from_millis(10)).await;
            }

            let servers = crate::settings::remote_servers_snapshot(&rt.state);
            assert_eq!(servers.len(), 1);
            assert_eq!(servers[0].id, saved_id);
            assert_eq!(servers[0].base_url, address);

            rt.frame(0.0);
            rt.frame(0.02);
            let row_key = format!("launcher-saved-server-{saved_id}");
            assert!(
                rt.find(&row_key).is_some(),
                "newly added server row must appear in Browse immediately without opening Settings"
            );
            http.quiet().await;
        });
    }

    #[test]
    fn browse_add_rejects_unverified_backend_without_starting_probe() {
        let mut state = crate::init();
        let backend = crate::backend::Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.client.require_attestation();
        assert!(!crate::settings::ServerOwner::backend_verified(&backend));
        let mut launcher = Launcher::fixture();
        launcher.connection = Some(backend);
        launcher.version_meta = Some(VersionMeta::fixture_local_servers());
        launcher.server_add.input = TextEdit::new("https://docs.example.test");
        state.screen = Screen::Launcher(Box::new(launcher));
        let mut rt = rune::Runtime::new(
            state,
            |_, _| rune::el(),
            (100.0, 100.0),
            rune::Env::default(),
        );
        rt.update(submit);
        assert!(
            !rt.state
                .screen
                .launcher()
                .unwrap()
                .server_add
                .is_busy_for_test(),
            "unverified backend must not start a probe or write flight"
        );
    }
}

pub(crate) fn view(s: &State, disabled: bool, stacked_browse_height: Option<f32>) -> El {
    let Some(l) = s.screen.launcher() else {
        return rune::el();
    };
    let state = &l.server_add;
    let scope = s.input_scope.clone();
    let field_disabled = disabled || state.busy;
    let placeholder = t("folderSelection.browseMenu.addField");
    let input = layout::hinted_literal_field(&state.input, placeholder)
        .disabled(field_disabled)
        .label(placeholder)
        .input_mode(rune::InputMode::Url)
        .autofill(rune::Autofill::Off)
        .on_edit({
            let scope = scope.clone();
            move |s: &mut State| {
                if s.current_scope(&scope)
                    && let Some(l) = s.screen.launcher_mut()
                {
                    &mut l.server_add.input
                } else {
                    &mut s.rejected_edit
                }
            }
        })
        .on_change(screen::action_tx(&scope, |s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                let allowed = secret_entry_allowed(l);
                l.server_add.on_input_changed(allowed);
            }
        }))
        .on_submit(screen::action_tx(&scope, submit));

    let error_msg = state.error.map(|key| {
        let name = state.error_server.as_deref().unwrap_or_default();
        let translated = catalogue::format(locale(), key, &[("name", name)]);
        if !name.is_empty() && key != "remoteBrowse.pairAgain" {
            format!("{name} · {translated}")
        } else {
            translated
        }
    });
    let skip_tls_el = state.tls_failed_for.is_some().then(|| {
        rune_theme_codenomad::selection_controls::Checkbox::compact(
            t("folderSelection.browseMenu.skipTls"),
            state.skip_tls,
        )
        .disabled(field_disabled)
        .on_toggle_tx(screen::action_tx(&scope, |s, _| {
            if let Some(l) = s.screen.launcher_mut() {
                l.server_add.skip_tls = !l.server_add.skip_tls;
            }
        }))
        .build()
        .key(SKIP_TLS_KEY)
    });
    let submit_disabled = field_disabled || state.input.text.trim().is_empty();
    let on_submit_hold: Option<Box<dyn Fn(&mut State, bool, &mut Tx) + 'static>> =
        stacked_browse_height.map(|height| {
            let hold_scope = scope.clone();
            Box::new(move |s: &mut State, held: bool, _: &mut Tx| {
                if !held {
                    if let Some(l) = s.screen.launcher_mut() {
                        l.server_add.release_browse_height();
                    }
                    return;
                }
                if s.current_scope(&hold_scope)
                    && let Some(l) = s.screen.launcher_mut()
                {
                    l.server_add.hold_browse_height(height);
                }
            }) as Box<dyn Fn(&mut State, bool, &mut Tx) + 'static>
        });
    let field = theme::server_add_field(
        input,
        INPUT_KEY,
        SUBMIT_KEY,
        t("folderSelection.browseMenu.add"),
        submit_disabled,
        screen::action_tx(&scope, submit),
        on_submit_hold,
        error_msg.as_deref(),
        skip_tls_el,
    );
    #[cfg(not(target_arch = "wasm32"))]
    {
        use rune_theme_codenomad::{Space, layout::Layout};
        let waiting = state
            .access_request
            .waiting_view(screen::action(&scope, |s| {
                if let Some(l) = s.screen.launcher_mut() {
                    l.server_add.access_request.toggle_info();
                }
            }));
        let action = (!state.access_request.active()
            && secret_entry_allowed(l)
            && codenomad_client::device_approval::https_origin(&state.input.text).is_some())
        .then(|| {
            layout::button_tx(
                t("remoteControl.approval.request"),
                field_disabled,
                screen::action_tx(&scope, request_access),
            )
            .key("browse-request-device-access")
        });
        let cancel = state.access_request.cancellable().then(|| {
            layout::button_tx(
                t("alertDialog.actions.cancel"),
                false,
                screen::action_tx(&scope, |s, _| {
                    if let Some(l) = s.screen.launcher_mut()
                        && l.server_add.access_request.cancel_wait()
                    {
                        l.server_add.flight = None;
                        l.server_add.busy = false;
                    }
                }),
            )
            .key("browse-cancel-device-access")
        });
        let extra_block = (waiting.is_some() || cancel.is_some() || action.is_some()).then(|| {
            theme::section_padding(
                rune::col()
                    .full_width()
                    .separate(Space::Xs)
                    .children(waiting.map(|view| view.key("browse-device-approval-waiting")))
                    .children(cancel)
                    .children(action),
            )
        });
        rune::col()
            .full_width()
            .child(field.key("browse-server-address-field"))
            .children(extra_block)
    }
    #[cfg(target_arch = "wasm32")]
    field
}
