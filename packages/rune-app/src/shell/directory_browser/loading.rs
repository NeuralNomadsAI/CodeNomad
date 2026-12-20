use super::{InFlight, LoadError, NEW_FOLDER_INPUT, PATH_FIELD, actions::navigate, is_open};
use crate::{State, platform, shell::blocked_by_higher_modal, strings::t};
use codenomad_client::{bounded, folders::Folder};
use rune::Tx;

pub(super) fn start_load(s: &mut State, path: Option<String>, fallback_on_error: bool) {
    let input_at_request = s.shell.directory_browser.path_input.text.clone();
    start_load_with_snapshot(s, path, fallback_on_error, input_at_request);
}

fn start_load_with_snapshot(
    s: &mut State,
    path: Option<String>,
    fallback_on_error: bool,
    input_at_request: String,
) {
    let Some(backend) = s.shell.directory_browser.backend.clone() else {
        return;
    };
    let connection_generation = s.shell.directory_browser.connection_generation;
    s.shell.directory_browser.request_id = s.shell.directory_browser.request_id.wrapping_add(1);
    let request_id = s.shell.directory_browser.request_id;
    let (out, rx) = bounded(1);
    let wake = s.wake.clone();
    let requested = path.clone();
    s.shell.directory_browser.error = None;
    s.shell.directory_browser.in_flight = Some(InFlight {
        request_id,
        connection_generation,
        requested_path: path.clone(),
        input_at_request,
        fallback_on_error,
        rx,
    });
    platform::spawn(async move {
        let result = backend
            .folders(requested.as_deref())
            .await
            .map_err(|err| err.to_string());
        let _ = out.send(result).await;
        wake();
    });
}

fn sort_folders(folders: &mut [Folder]) {
    folders.sort_by(|a, b| {
        a.name
            .to_lowercase()
            .cmp(&b.name.to_lowercase())
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.path.cmp(&b.path))
    });
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(target) = s.shell.directory_browser.pending_restore_focus.take() {
        if !is_open(s) && tx.focused().is_none() {
            tx.return_focus(target, tx.focus_visible());
        }
        changed = true;
    }
    if !is_open(s) {
        if s.shell.directory_browser.open {
            s.shell.directory_browser.dismiss();
            return true;
        }
        return changed;
    }
    let current_conn_gen = s
        .screen
        .launcher()
        .filter(|l| l.connection.is_some() && !l.authentication_required)
        .map(|l| l.connection_generation());
    if blocked_by_higher_modal(s)
        || current_conn_gen != Some(s.shell.directory_browser.connection_generation)
    {
        s.shell.directory_browser.dismiss();
        tx.instant();
        return true;
    }
    if let Some(create) = s.shell.directory_browser.create_in_flight.as_ref()
        && let Ok(result) = create.rx.try_recv()
    {
        let finished = s
            .shell
            .directory_browser
            .create_in_flight
            .take()
            .expect("in-flight folder creation");
        if finished.request_id == s.shell.directory_browser.create_request_id
            && finished.connection_generation == s.shell.directory_browser.connection_generation
        {
            match result {
                Ok(created) => {
                    navigate(s, Some(created.path), tx);
                    tx.focus_when_shown(PATH_FIELD, true);
                }
                Err(err) => {
                    let message = err.trim();
                    s.shell.directory_browser.create_error = Some(
                        if message.is_empty() || message.contains(char::is_control) {
                            t("directoryBrowser.createFolder.errorFallback").to_owned()
                        } else {
                            message.to_owned()
                        },
                    );
                    if s.shell.directory_browser.create_open {
                        tx.focus(NEW_FOLDER_INPUT, tx.focus_visible());
                    }
                }
            }
            tx.instant();
            changed = true;
        }
    }
    let Some(in_flight) = s.shell.directory_browser.in_flight.as_ref() else {
        return changed;
    };
    let Ok(result) = in_flight.rx.try_recv() else {
        return changed;
    };
    let finished = s
        .shell
        .directory_browser
        .in_flight
        .take()
        .expect("in-flight directory listing");
    if finished.request_id != s.shell.directory_browser.request_id
        || finished.connection_generation != s.shell.directory_browser.connection_generation
    {
        return true;
    }
    match result {
        Ok(mut listing) => {
            sort_folders(&mut listing.folders);
            let next_path = listing.absolute.unwrap_or_default();
            let browser = &mut s.shell.directory_browser;
            browser.drives_sentinel = next_path.is_empty().then(|| listing.current.clone());
            browser.current_path = next_path.clone();
            browser.current_server_path = (!next_path.is_empty()).then_some(listing.current);
            browser.parent_path = listing.parent;
            browser.home_path = listing.home;
            browser.folders = listing.folders;
            if !browser.path_input.is_composing()
                && browser.path_input.text == finished.input_at_request
            {
                browser.path_input.replace_text(&next_path);
            }
            browser.selected = None;
            browser.ignore_pointer_hover = true;
            browser.error = None;
        }
        Err(_) if finished.fallback_on_error && finished.requested_path.is_some() => {
            start_load_with_snapshot(s, None, false, finished.input_at_request);
        }
        Err(_) => {
            s.shell.directory_browser.error = Some(LoadError {
                requested_path: finished.requested_path,
            });
        }
    }
    tx.instant();
    true
}
