use super::memory;
#[cfg(any(target_arch = "wasm32", mobile))]
use super::web;
use crate::State;
#[cfg(any(target_arch = "wasm32", mobile))]
use crate::strings;

pub(crate) fn poll_window_actions(s: &mut State, tx: &mut rune::Tx) -> bool {
    let policy_changed = s
        .screen
        .launcher()
        .and_then(|l| l.saved_server.as_ref())
        .is_some_and(|selected| {
            let prefs = s.settings.shared.borrow();
            prefs
                .saved(codenomad_client::settings::Owner::State)
                .is_some()
                && (!prefs.multi_backend()
                    || !prefs.remote_servers().iter().any(|profile| {
                        codenomad_client::settings::servers::same_destination(
                            profile,
                            &selected.profile,
                        )
                    }))
        });
    let invalidate_saved_server = s.settings.hooks.invalidate_saved_server;
    let changed = (policy_changed && invalidate_saved_server(s, tx))
        | memory::cleanup::poll(s, tx)
        | poll_server_open(s, tx)
        | restore_saved_server(s);
    #[cfg(any(target_arch = "wasm32", mobile))]
    return changed
        | s.settings.web.poll_window_actions(
            &s.settings.shared.borrow(),
            s.settings.transcript_filters.is_open(&s.input_scope),
            !web::pairing_required(s),
            tx,
        );
    #[cfg(not(any(target_arch = "wasm32", mobile)))]
    changed
}

fn restore_saved_server(s: &mut State) -> bool {
    let Some((id, server)) = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.waiting_saved_server(s))
    else {
        return false;
    };
    let server = server.to_owned();
    let (profile, allow_secrets) = {
        let prefs = s.settings.shared.borrow();
        if !prefs.multi_backend() || !prefs.can_retry() || prefs.transport_lost() {
            return false;
        }
        let profile = prefs
            .remote_servers()
            .into_iter()
            .find(|profile| profile.id == id);
        let allow_secrets = prefs.backend.as_ref().is_some_and(|host| {
            codenomad_client::http::is_loopback_http_url(&host.base)
                || host.base.starts_with("https://")
        });
        (profile, allow_secrets)
    };
    let restore_saved_server = s.settings.hooks.restore_saved_server;
    profile.is_some_and(|profile| restore_saved_server(s, profile, server, allow_secrets))
}

#[cfg(not(any(target_arch = "wasm32", mobile)))]
pub(crate) fn register_opener(s: &mut State, handle: rune::WindowHandle) {
    s.settings.opener = Some(handle);
}

fn poll_server_open(s: &mut State, tx: &mut rune::Tx) -> bool {
    let (intent, eligible, wake) = {
        let mut prefs = s.settings.shared.borrow_mut();
        let Some(intent) = prefs.server_open.take() else {
            return false;
        };
        let eligible = prefs.binding_epoch() == intent.binding
            && prefs.multi_backend()
            && prefs.can_retry()
            && !prefs.transport_lost()
            && prefs.remote_servers().iter().any(|profile| {
                codenomad_client::settings::servers::same_destination(profile, &intent.profile)
            });
        (intent, eligible, prefs.window_wake.clone())
    };
    let Some(receipt) = intent.receipt.upgrade() else {
        return false;
    };
    let select_saved_server = s.settings.hooks.select_saved_server;
    let accepted = eligible && select_saved_server(s, intent.profile, intent.allow_secrets, tx);
    receipt.set(Some(accepted));
    if let Some(wake) = wake {
        wake();
    }
    if accepted {
        #[cfg(not(any(target_arch = "wasm32", mobile)))]
        if let Some(opener) = &s.settings.opener {
            opener.focus();
        }
        #[cfg(any(target_arch = "wasm32", mobile))]
        web::finish_server_open(s);
    }
    true
}

#[cfg(any(target_arch = "wasm32", mobile))]
pub(crate) fn poll_stats(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
    let paired = !web::pairing_required(s);
    let mut shared = s.settings.shared.borrow_mut();
    let language = shared.locale().unwrap_or_else(strings::locale);
    strings::with_locale(language, || {
        s.settings
            .web
            .poll_stats(&mut shared, &s.wake, paired, now, tx)
    })
}
