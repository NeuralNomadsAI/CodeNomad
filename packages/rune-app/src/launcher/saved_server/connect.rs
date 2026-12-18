use super::super::{Launcher, Reply, State, TextEdit, Tx, VersionMeta, remote_recents};
use super::{
    Selection,
    host::{has_restorable_home, host},
    selection::activate,
};
use codenomad_client::settings::servers::{RemoteServerProfile, ServerError, open_profile};

pub(in crate::launcher) fn connect(l: &mut Launcher) {
    connect_with(l, false, false);
}

#[cfg(not(target_arch = "wasm32"))]
pub(in crate::launcher) fn can_request_access(l: &Launcher) -> bool {
    l.error != Some(ServerError::PinMismatch.error_key())
        && l.saved_server.as_ref().is_some_and(|s| {
            s.allow_secrets
                && s.profile.ssh.is_none()
                && !s.profile.skip_tls_verify
                && codenomad_client::device_approval::https_origin(&s.profile.base_url).is_some()
        })
}

#[cfg(not(target_arch = "wasm32"))]
pub(in crate::launcher) fn request_access(s: &mut State, _: &mut Tx) {
    if let Some(l) = s.screen.launcher_mut().filter(|l| can_request_access(l)) {
        connect_with(l, true, false);
    }
}

pub(super) fn connect_with(l: &mut Launcher, request_access: bool, browse: bool) {
    if l.pending {
        return;
    }
    let Some(host) = host(l).cloned() else { return };
    let Some(selection) = &mut l.saved_server else {
        return;
    };
    let profile = selection.profile.clone();
    let username = selection.username.text.trim().to_owned();
    let password = std::mem::take(&mut l.password.text);
    l.password = TextEdit::default();
    let pairing = if request_access {
        String::new()
    } else {
        selection.pairing.text.trim().to_owned()
    };
    selection.pairing = TextEdit::default();
    if !selection.allow_secrets && (!password.is_empty() || !pairing.is_empty()) {
        l.error = Some(ServerError::SecretEntryForbidden.error_key());
        return;
    }
    if pairing.is_empty() && l.error == Some(ServerError::PinMismatch.error_key()) {
        return;
    }
    let expected_server = l
        .server_id
        .clone()
        .or_else(|| selection.expected_server.clone());
    #[cfg(not(target_arch = "wasm32"))]
    let access = request_access.then(|| l.access_request.begin());
    #[cfg(not(target_arch = "wasm32"))]
    let password_required = l.password_required;
    #[cfg(not(target_arch = "wasm32"))]
    let wake = l.wake.clone();
    #[cfg(all(test, feature = "test-support", not(target_arch = "wasm32")))]
    let loopback = l.pairing_loopback_base.clone();
    // Retain only histories still held by a tab or a pending write.
    l.saved_histories.retain_mut(|history| {
        history.written = false;
        std::sync::Arc::strong_count(&history.rows) > 1
    });
    l.saved_server_connecting = true;
    l.launch_job("remoteBrowse.unreachable", true, async move {
        #[cfg(not(target_arch = "wasm32"))]
        let pairing = if let Some(access) = access {
            match super::super::access_request::saved_link(
                &profile.base_url,
                profile.tls_pin.clone(),
                access,
                &wake,
                #[cfg(all(test, feature = "test-support"))]
                loopback.as_deref(),
            )
            .await
            {
                Ok(link) => link,
                Err(error) => {
                    return Ok(Reply::ConnectFailed {
                        error: error.message_key(),
                        password_required,
                        clear_saved_pairing: false,
                    });
                }
            }
        } else {
            pairing
        };
        let username = if username.is_empty() {
            "codenomad"
        } else {
            &username
        };
        let backend = match open_profile(
            &host,
            &profile,
            (pairing.is_empty() && !password.is_empty()).then_some((username, password.as_str())),
            (!pairing.is_empty()).then_some(pairing.as_str()),
            expected_server.as_deref(),
        )
        .await
        {
            Ok(backend) => backend,
            Err(error) => {
                return Ok(Reply::ConnectFailed {
                    error: error.error_key(),
                    password_required: !pairing.is_empty()
                        || matches!(error, ServerError::Auth | ServerError::PinMismatch),
                    clear_saved_pairing: false,
                });
            }
        };
        let (server, meta, projects, recents_state) = if expected_server.is_none() {
            let (attested, (projects, recents_state)) = codenomad_client::runtime::zip(
                backend.attest_server_meta(),
                codenomad_client::runtime::zip(
                    backend.projects(),
                    codenomad_client::settings::Owner::State.read(&backend),
                ),
            )
            .await;
            let (server, meta) = attested?;
            (server, meta, projects?, recents_state)
        } else {
            let (server, meta) = backend.attest_server_meta().await?;
            if expected_server.is_some_and(|expected| expected != server) {
                return Ok(Reply::ConnectFailed {
                    error: "remoteBrowse.incompatible",
                    password_required: false,
                    clear_saved_pairing: false,
                });
            }
            let (projects, recents_state) = codenomad_client::runtime::zip(
                backend.projects(),
                codenomad_client::settings::Owner::State.read(&backend),
            )
            .await;
            (server, meta, projects?, recents_state)
        };
        let version_meta = VersionMeta::from_json(&meta);
        let recents = recents_state.ok().and_then(remote_recents::snapshot);
        Ok(Reply::SavedServerConnected(
            backend,
            projects,
            server,
            version_meta,
            recents,
            browse,
        ))
    });
}

pub(crate) fn restore(
    s: &mut State,
    profile: RemoteServerProfile,
    server: String,
    allow_secrets: bool,
) -> bool {
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if l.saved_server.is_some() || l.pending || l.project.is_some() || !has_restorable_home(l) {
        return false;
    }
    activate(
        l,
        Some(Selection {
            profile,
            connection: None,
            allow_secrets,
            expected_server: Some(server),
            recent_folders: Default::default(),
            username: TextEdit::default(),
            pairing: TextEdit::default(),
            info_open: false,
        }),
    );
    connect(l);
    true
}

pub(crate) fn reconnect(s: &mut State) -> bool {
    let Some(l) = s.screen.launcher_mut().filter(|l| l.saved_server.is_some()) else {
        return false;
    };
    if !l.pending {
        l.authentication_required = l.project.is_some();
        connect(l);
        s.show_launcher();
    }
    true
}

pub(in crate::launcher) fn secrets(l: &Launcher) -> bool {
    l.password_required
        && l.saved_server
            .as_ref()
            .is_some_and(|selected| selected.allow_secrets)
}

pub(in crate::launcher) fn can_forget(l: &Launcher) -> bool {
    l.error == Some(ServerError::Identity.error_key())
        && l.project.is_none()
        && l.saved_server
            .as_ref()
            .is_some_and(|selection| selection.expected_server.is_none())
}

pub(in crate::launcher) fn forget(s: &mut State, _: &mut Tx) {
    let Some(l) = s
        .screen
        .launcher_mut()
        .filter(|l| can_forget(l) && !l.pending)
    else {
        return;
    };
    let Some(backend) = host(l).cloned() else {
        return;
    };
    let Some(id) = l
        .saved_server
        .as_ref()
        .map(|selection| selection.profile.id.clone())
    else {
        return;
    };
    l.saved_server_connecting = true;
    l.launch_job("remoteBrowse.unreachable", true, async move {
        codenomad_client::settings::servers::forget(&backend, &id)
            .await
            .map_err(|error| error.error_key())?;
        Ok(Reply::SavedServerForgotten)
    });
}
