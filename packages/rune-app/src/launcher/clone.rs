//! Clone repository dialog and destination suggestion for the Home launcher.
//! Mirrors `packages/ui/src/lib/clone-destination.ts` and `new-instance-dialogs.tsx`.
use crate::{
    State,
    backend::Backend,
    launcher, screen,
    shell::directory_browser,
    strings::{locale, t, with_locale},
    workspace,
};
use codenomad_client::{Receiver, bounded};
use rune::{El, Key, KeyEvent, Mods, Tx, edit::TextEdit};
use rune_theme_codenomad::{field_kit, launcher::dialogs, layout};
use std::{rc::Rc, time::Duration};

pub(crate) const CLONE_BUTTON_KEY: &str = "clone-repository";
/// Cloning a large repository over Git can easily exceed the 30 s default HTTP timeout.
pub(crate) const CLONE_REQUEST_TIMEOUT: Duration = Duration::from_secs(30 * 60);

enum CloneError {
    Unauthorized(Backend),
    Message(String),
    Fallback,
}

struct InFlightClone {
    generation: u64,
    connection_generation: u64,
    rx: Receiver<Result<String, CloneError>>,
}

#[derive(Default)]
pub(crate) struct CloneState {
    open: bool,
    browsing_destination: bool,
    browsing_scope: Option<Rc<()>>,
    scope: Option<Rc<()>>,
    repository_url: TextEdit,
    destination_path: TextEdit,
    clone_parent: Option<String>,
    last_clone_parent: Option<String>,
    destination_edited: bool,
    cleanup: bool,
    error: Option<String>,
    preserve_error_on_reopen: bool,
    generation: u64,
    in_flight: Option<InFlightClone>,
    return_focus: Option<String>,
}

impl CloneState {
    pub(crate) fn reset_for_connection_change(&mut self) {
        self.open = false;
        self.browsing_destination = false;
        self.browsing_scope = None;
        self.scope = None;
        self.repository_url = TextEdit::new("");
        self.destination_path = TextEdit::new("");
        self.clone_parent = None;
        self.last_clone_parent = None;
        self.destination_edited = false;
        self.cleanup = false;
        self.error = None;
        self.preserve_error_on_reopen = false;
        self.in_flight = None;
        self.return_focus = None;
        self.generation = self.generation.wrapping_add(1);
    }

    fn reset_form(&mut self) {
        self.repository_url = TextEdit::new("");
        self.destination_path = TextEdit::new("");
        self.clone_parent = None;
        self.destination_edited = false;
        self.cleanup = false;
        self.error = None;
        self.preserve_error_on_reopen = false;
    }
}

/// The folder `git clone` creates for a repository: its last path segment without `.git`.
pub(crate) fn repository_folder_name(repository_url: &str) -> String {
    let source = repository_url.trim();
    let has_scheme = source.find("://").is_some_and(|idx| {
        let prefix = &source[..idx];
        let mut chars = prefix.chars();
        chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '.' | '-'))
    });
    let without_query = if has_scheme {
        match source.find(['?', '#']) {
            Some(pos) => &source[..pos],
            None => source,
        }
    } else {
        source
    };
    let mut path = without_query.trim_end_matches(['/', '\\']);
    // Compare ASCII bytes before slicing so non-ASCII URLs (e.g. `dépôt`) never split a char.
    let bytes = path.as_bytes();
    if bytes.len() >= 5
        && matches!(bytes[bytes.len() - 5], b'/' | b'\\')
        && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".git")
    {
        path = path[..bytes.len() - 5].trim_end_matches(['/', '\\']);
    }
    let last = path.rsplit(['/', '\\', ':']).next().unwrap_or("");
    let last_bytes = last.as_bytes();
    let stripped = if last_bytes.len() >= 4
        && last_bytes[last_bytes.len() - 4..].eq_ignore_ascii_case(b".git")
    {
        &last[..last_bytes.len() - 4]
    } else {
        last
    };
    if stripped == "." || stripped == ".." {
        String::new()
    } else {
        stripped.to_owned()
    }
}

fn is_unc_share_root(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() < 5 || !matches!(bytes[0], b'/' | b'\\') || !matches!(bytes[1], b'/' | b'\\') {
        return false;
    }
    let rest = &path[2..];
    let trimmed = rest.strip_suffix(['/', '\\']).unwrap_or(rest);
    let mut parts = trimmed.split(['/', '\\']);
    matches!(
        (parts.next(), parts.next(), parts.next()),
        (Some(server), Some(share), None) if !server.is_empty() && !share.is_empty()
    )
}

/// The folder containing `path`, keeping a root's trailing separator (`D:\`, `/`, `\\server\share\`).
pub(crate) fn parent_directory(path: &str) -> String {
    if is_unc_share_root(path) {
        return if path.ends_with(['/', '\\']) {
            path.to_owned()
        } else {
            let sep = path.chars().next().unwrap_or('\\');
            format!("{path}{sep}")
        };
    }
    // Strip a trailing separator run only when preceded by a non-separator, non-colon character,
    // matching Solid's `path.replace(/(?<=[^\\/:])[\\/]+$/, "")`.
    let without_trailing = path.trim_end_matches(['/', '\\']);
    let trimmed = if !without_trailing.is_empty()
        && !without_trailing.ends_with(':')
        && without_trailing.len() < path.len()
    {
        without_trailing
    } else {
        path
    };
    let index = match (trimmed.rfind('/'), trimmed.rfind('\\')) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    let Some(idx) = index else {
        return String::new();
    };
    let parent = &trimmed[..idx];
    if parent.is_empty() || parent.ends_with(':') {
        trimmed[..=idx].to_owned()
    } else {
        parent.to_owned()
    }
}

/// The suggested clone destination: the repository's folder inside `parent`.
pub(crate) fn suggest_clone_destination(parent: Option<&str>, repository_url: &str) -> String {
    let name = repository_folder_name(repository_url);
    let Some(parent) = parent.filter(|p| !p.is_empty()) else {
        return String::new();
    };
    if name.is_empty() {
        return String::new();
    }
    let sep = if parent.contains('\\') && !parent.contains('/') {
        '\\'
    } else {
        '/'
    };
    if parent.ends_with(['/', '\\']) {
        format!("{parent}{name}")
    } else {
        format!("{parent}{sep}{name}")
    }
}

pub(crate) fn host_supports_clone(s: &State) -> bool {
    s.screen
        .launcher()
        .filter(|l| l.saved_server.is_none())
        .and_then(|l| l.connection.as_ref())
        .is_some_and(|backend| backend.client.supports("workspace-clone"))
}

pub(crate) fn is_open(s: &State) -> bool {
    s.screen.launcher().is_some_and(|l| {
        l.clone.open
            && l.clone
                .scope
                .as_ref()
                .is_some_and(|scope| s.current_scope(scope))
    })
}

pub(crate) fn is_composing(s: &State) -> bool {
    is_open(s)
        && s.screen.launcher().is_some_and(|l| {
            l.clone.repository_url.is_composing() || l.clone.destination_path.is_composing()
        })
}

fn blocked_by_higher_modal(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::chat::authentication::open(s) {
        return true;
    }
    s.screen
        .launcher()
        .is_some_and(|l| l.authentication_required)
}

fn default_recent_path(s: &State) -> Option<String> {
    launcher::recent::collect_recent_entries(s)
        .into_iter()
        .find(|entry| entry.can_seed_clone())
        .map(|entry| entry.path)
}

fn suggested_clone_parent(s: &State) -> Option<String> {
    let l = s.screen.launcher()?;
    if let Some(parent) = l.clone.clone_parent.as_ref().filter(|p| !p.is_empty()) {
        return Some(parent.clone());
    }
    if let Some(last) = l
        .clone
        .last_clone_parent
        .as_ref()
        .filter(|p| !p.is_empty())
        .cloned()
        .or_else(|| crate::settings::last_clone_parent(s))
    {
        return Some(last);
    }
    let recent = default_recent_path(s)?;
    let parent = parent_directory(&recent);
    (!parent.is_empty()).then_some(parent)
}

fn clone_destination_browse_path(s: &State) -> Option<String> {
    let l = s.screen.launcher()?;
    let dest = l.clone.destination_path.text.trim();
    if dest.is_empty() {
        return suggested_clone_parent(s);
    }
    if l.clone.clone_parent.as_deref() == Some(dest) {
        return Some(dest.to_owned());
    }
    let parent = parent_directory(dest);
    if parent.is_empty() {
        Some(dest.to_owned())
    } else {
        Some(parent)
    }
}

pub(crate) fn open(s: &mut State, tx: &mut Tx) -> bool {
    if is_open(s)
        || blocked_by_higher_modal(s)
        || !host_supports_clone(s)
        || !workspace::input_ready(s)
    {
        return false;
    }
    let busy = s
        .screen
        .launcher()
        .is_none_or(|l| l.connection.is_none() || l.authentication_required || l.pending);
    if busy {
        return false;
    }
    launcher::dismiss_recent_menu(s, tx);
    let scope = s.input_scope.clone();
    let return_focus = tx
        .focused()
        .map(str::to_owned)
        .or_else(|| Some(CLONE_BUTTON_KEY.to_owned()));
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if l.clone.in_flight.is_none() && !l.clone.preserve_error_on_reopen {
        l.clone.reset_form();
    }
    l.clone.preserve_error_on_reopen = false;
    l.clone.open = true;
    l.clone.browsing_destination = false;
    l.clone.browsing_scope = None;
    l.clone.scope = Some(scope);
    l.clone.return_focus = return_focus;
    tx.focus_when_shown(dialogs::CLONE_REPO_FIELD, true);
    tx.instant();
    true
}

pub(crate) fn close(s: &mut State, tx: &mut Tx) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if !l.clone.open {
        return;
    }
    l.clone.open = false;
    l.clone.browsing_destination = false;
    l.clone.browsing_scope = None;
    if l.clone.in_flight.is_none() {
        l.clone.preserve_error_on_reopen = false;
    }
    let return_focus = l.clone.return_focus.take();
    if let Some(target) = return_focus {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

fn on_repository_url_changed(s: &mut State) {
    let parent = suggested_clone_parent(s);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if !l.clone.destination_edited {
        let suggested = suggest_clone_destination(parent.as_deref(), &l.clone.repository_url.text);
        l.clone.destination_path = TextEdit::new(&suggested);
    }
}

#[cfg(test)]
pub(crate) fn set_repository_url_for_test(s: &mut State, url: &str) {
    if let Some(l) = s.screen.launcher_mut() {
        l.clone.repository_url = TextEdit::new(url);
    }
    on_repository_url_changed(s);
}

fn on_destination_changed(s: &mut State) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    l.clone.destination_edited = !l.clone.destination_path.text.trim().is_empty();
}

fn choose_clone_parent(s: &mut State, path: String) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let repo_url = l.clone.repository_url.text.clone();
    l.clone.clone_parent = Some(path.clone());
    l.clone.destination_edited = false;
    let next_dest = if repo_url.trim().is_empty() {
        path
    } else {
        suggest_clone_destination(Some(&path), &repo_url)
    };
    l.clone.destination_path = TextEdit::new(&next_dest);
}

fn toggle_cleanup(s: &mut State, tx: &mut Tx) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.clone.in_flight.is_some() {
        return;
    }
    l.clone.cleanup = !l.clone.cleanup;
    tx.instant();
}

fn browse_destination(s: &mut State, tx: &mut Tx) {
    if !is_open(s)
        || s.screen
            .launcher()
            .is_none_or(|l| l.clone.in_flight.is_some())
    {
        return;
    }
    let start = clone_destination_browse_path(s);
    let scope = s.input_scope.clone();
    if let Some(l) = s.screen.launcher_mut() {
        l.clone.open = false;
        l.clone.browsing_destination = true;
        l.clone.browsing_scope = Some(scope.clone());
    }
    let on_select: directory_browser::SelectCallback =
        Rc::new(move |s: &mut State, path: String, tx: &mut Tx| {
            if !s.current_scope(&scope) {
                return;
            }
            choose_clone_parent(s, path);
            if let Some(l) = s.screen.launcher_mut() {
                l.clone.browsing_destination = false;
                l.clone.browsing_scope = None;
                l.clone.open = true;
                l.clone.scope = Some(scope.clone());
            }
            tx.focus_when_shown(dialogs::CLONE_DEST_FIELD, true);
            tx.instant();
        });
    if !directory_browser::open_with_callback(
        s,
        start,
        Some(dialogs::CLONE_DEST_FIELD.to_owned()),
        Some(on_select),
        tx,
    ) {
        if let Some(l) = s.screen.launcher_mut() {
            l.clone.browsing_destination = false;
            l.clone.browsing_scope = None;
            l.clone.open = true;
        }
        tx.instant();
    }
}

fn submit(s: &mut State, tx: &mut Tx) {
    let Some((backend, connection_generation, generation, repo_url, dest_path, cleanup, wake)) =
        s.screen.launcher_mut().and_then(|l| {
            if !l.clone.open || l.clone.in_flight.is_some() {
                return None;
            }
            let repo = l.clone.repository_url.text.trim().to_owned();
            let dest = l.clone.destination_path.text.trim().to_owned();
            if repo.is_empty() || dest.is_empty() {
                l.clone.error = Some(t("folderSelection.clone.dialog.errorRequired").to_owned());
                return None;
            }
            let backend = l.connection.clone()?;
            l.clone.error = None;
            l.clone.generation = l.clone.generation.wrapping_add(1);
            Some((
                backend,
                l.connection_generation,
                l.clone.generation,
                repo,
                dest,
                l.clone.cleanup,
                l.wake.clone(),
            ))
        })
    else {
        tx.instant();
        return;
    };

    let (out, rx) = bounded(1);
    if let Some(l) = s.screen.launcher_mut() {
        l.clone.in_flight = Some(InFlightClone {
            generation,
            connection_generation,
            rx,
        });
    }
    let url = format!("{}api/workspaces/clone", backend.base);
    let body = serde_json::json!({
        "repositoryUrl": repo_url,
        "destinationPath": dest_path,
        "cleanup": cleanup,
    })
    .to_string();
    crate::platform::spawn(async move {
        let outcome = send_clone_request(&backend, &url, body).await;
        let _ = out.send(outcome).await;
        wake();
    });
    tx.instant();
}

async fn send_clone_request(
    backend: &Backend,
    url: &str,
    body: String,
) -> Result<String, CloneError> {
    let response = backend
        .client
        .post(url)
        .timeout(CLONE_REQUEST_TIMEOUT)
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|_| CloneError::Fallback)?;
    let status = response.status();
    let text = response.text().await.map_err(|_| CloneError::Fallback)?;
    if status.as_u16() == 401 {
        return Err(CloneError::Unauthorized(backend.clone()));
    }
    if !status.is_success() {
        let msg = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|value| {
                value["error"]
                    .as_str()
                    .or_else(|| value["message"].as_str())
                    .map(str::trim)
                    .filter(|m| !m.is_empty())
                    .map(str::to_owned)
            })
            .or_else(|| {
                let trimmed = text.trim();
                (!trimmed.is_empty()).then(|| trimmed.to_owned())
            });
        return match msg {
            Some(m) => Err(CloneError::Message(m)),
            None => Err(CloneError::Fallback),
        };
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| CloneError::Fallback)?;
    parsed["path"]
        .as_str()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .ok_or(CloneError::Fallback)
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;

    // If the user cancelled the destination browser in the same scope, reopen the Clone dialog cleanly.
    let browse_state = s.screen.launcher().and_then(|l| {
        (l.clone.browsing_destination && !directory_browser::is_open(s)).then(|| {
            l.clone
                .browsing_scope
                .as_ref()
                .is_some_and(|scope| s.current_scope(scope))
        })
    });
    if let Some(same_scope) = browse_state {
        let scope = s.input_scope.clone();
        if let Some(l) = s.screen.launcher_mut() {
            l.clone.browsing_destination = false;
            l.clone.browsing_scope = None;
            if same_scope {
                l.clone.open = true;
                l.clone.scope = Some(scope);
            }
        }
        if same_scope {
            tx.focus_when_shown(dialogs::CLONE_DEST_FIELD, true);
        }
        changed = true;
    }

    let outcome = s.screen.launcher_mut().and_then(|l| {
        let pending = l.clone.in_flight.as_ref()?;
        let result = pending.rx.try_recv().ok()?;
        let same = pending.generation == l.clone.generation
            && pending.connection_generation == l.connection_generation;
        l.clone.in_flight = None;
        same.then_some(result)
    });

    if let Some(result) = outcome {
        changed = true;
        match result {
            Ok(path) => {
                let parent = parent_directory(&path);
                let parent_trimmed = parent.trim().to_owned();
                if let Some(l) = s.screen.launcher_mut() {
                    l.clone.open = false;
                    l.clone.browsing_destination = false;
                    l.clone.browsing_scope = None;
                    l.clone.return_focus = None;
                    l.clone.reset_form();
                    if !parent_trimmed.is_empty() {
                        l.clone.last_clone_parent = Some(parent_trimmed.clone());
                    }
                }
                if !parent_trimmed.is_empty() {
                    crate::settings::set_last_clone_parent(s, &parent_trimmed);
                }
                launcher::choose_project(s, &path, tx);
            }
            Err(CloneError::Unauthorized(backend)) => {
                if let Some(l) = s.screen.launcher_mut() {
                    l.clone.open = false;
                    l.clone.browsing_destination = false;
                    l.clone.browsing_scope = None;
                }
                let _ = crate::settings::authentication_required(s, &backend);
            }
            Err(CloneError::Message(message)) => {
                if let Some(l) = s.screen.launcher_mut() {
                    l.clone.error = Some(message);
                    if !l.clone.open {
                        l.clone.preserve_error_on_reopen = true;
                    }
                }
            }
            Err(CloneError::Fallback) => {
                let loc = crate::settings::app_locale(s);
                let message = with_locale(loc, || t("alertDialog.fallbackTitle.error").to_owned());
                if let Some(l) = s.screen.launcher_mut() {
                    l.clone.error = Some(message);
                    if !l.clone.open {
                        l.clone.preserve_error_on_reopen = true;
                    }
                }
            }
        }
    }
    changed
}

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !is_open(s) || blocked_by_higher_modal(s) || is_composing(s) {
        return false;
    }
    if event.key == Key::Escape && event.mods == Mods::default() {
        let busy = s
            .screen
            .launcher()
            .is_some_and(|l| l.clone.in_flight.is_some());
        if !tx.key_repeat() && !busy {
            close(s, tx);
        }
        return true;
    }
    if event.key == Key::Enter
        && event.mods == Mods::default()
        && !matches!(
            tx.focused(),
            Some(
                dialogs::CLONE_CANCEL_BUTTON
                    | dialogs::CLONE_BROWSE_BUTTON
                    | dialogs::CLONE_CLEANUP_CHECKBOX
            )
        )
    {
        if !tx.key_repeat() {
            submit(s, tx);
        }
        return true;
    }
    false
}

pub(crate) fn overlay(s: &State, viewport: (f32, f32)) -> Option<El> {
    if !is_open(s) || blocked_by_higher_modal(s) {
        return None;
    }
    let l = s.screen.launcher()?;
    let scope = l
        .clone
        .scope
        .clone()
        .unwrap_or_else(|| s.input_scope.clone());
    let render_locale = locale();
    let busy = l.clone.in_flight.is_some();

    let repo_field = layout::hinted_literal_field(
        &l.clone.repository_url,
        t("folderSelection.clone.dialog.repositoryUrlPlaceholder"),
    )
    .disabled(busy)
    .label(t("folderSelection.clone.dialog.repositoryUrl"))
    .input_mode(rune::InputMode::Url)
    .on_edit({
        let scope = scope.clone();
        move |s: &mut State| {
            if s.current_scope(&scope)
                && let Some(l) = s.screen.launcher_mut()
            {
                &mut l.clone.repository_url
            } else {
                &mut s.rejected_edit
            }
        }
    })
    .on_change(screen::action_tx(&scope, |s, _| {
        on_repository_url_changed(s);
    }))
    .on_submit(screen::action_tx(&scope, move |s, tx| {
        with_locale(render_locale, || submit(s, tx));
    }))
    .build(&field_kit(layout::dark()))
    .key(dialogs::CLONE_REPO_FIELD);

    let dest_field = layout::hinted_literal_field(
        &l.clone.destination_path,
        t("folderSelection.clone.dialog.destinationPathPlaceholder"),
    )
    .disabled(busy)
    .label(t("folderSelection.clone.dialog.destinationPath"))
    .on_edit({
        let scope = scope.clone();
        move |s: &mut State| {
            if s.current_scope(&scope)
                && let Some(l) = s.screen.launcher_mut()
            {
                &mut l.clone.destination_path
            } else {
                &mut s.rejected_edit
            }
        }
    })
    .on_change(screen::action_tx(&scope, |s, _| {
        on_destination_changed(s);
    }))
    .on_submit(screen::action_tx(&scope, move |s, tx| {
        with_locale(render_locale, || submit(s, tx));
    }))
    .build(&field_kit(layout::dark()))
    .key(dialogs::CLONE_DEST_FIELD);

    let submit_label = if busy {
        t("folderSelection.clone.dialog.cloning")
    } else {
        t("folderSelection.clone.dialog.clone")
    };
    let key_scope = scope.clone();
    Some(dialogs::clone_dialog(
        t("folderSelection.clone.dialog.title"),
        t("folderSelection.clone.dialog.repositoryUrl"),
        repo_field,
        t("folderSelection.clone.dialog.destinationPath"),
        dest_field,
        t("folderSelection.clone.dialog.browseDestination"),
        t("folderSelection.clone.dialog.cleanupDestination"),
        l.clone.cleanup,
        l.clone.error.as_deref(),
        t("folderSelection.clone.dialog.cancel"),
        submit_label,
        busy,
        viewport,
        move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && with_locale(render_locale, || handle_key(s, event, tx))
        },
        screen::action_tx(&scope, move |s, tx| {
            with_locale(render_locale, || browse_destination(s, tx));
        }),
        screen::action_tx(&scope, toggle_cleanup),
        screen::action_tx(&scope, close),
        screen::action_tx(&scope, move |s, tx| {
            with_locale(render_locale, || submit(s, tx));
        }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clone_destination_suggestions_match_solid_contract() {
        assert_eq!(
            repository_folder_name("https://github.com/NeuralNomadsAI/CodeNomad.git"),
            "CodeNomad"
        );
        assert_eq!(
            repository_folder_name("https://github.com/org/repo.git?ref=main#readme"),
            "repo"
        );
        assert_eq!(
            repository_folder_name("git@github.com:org/my-project.git"),
            "my-project"
        );
        assert_eq!(repository_folder_name("/srv/repos/app/.git"), "app");
        assert_eq!(repository_folder_name("https://host/org/dépôt"), "dépôt");
        assert_eq!(
            repository_folder_name("https://host/org/dépôt.git"),
            "dépôt"
        );
        assert_eq!(
            repository_folder_name("https://host/org/dépôt/.git"),
            "dépôt"
        );
        assert_eq!(repository_folder_name("https://host/org/ôabc"), "ôabc");
        assert_eq!(repository_folder_name(".."), "");
        assert_eq!(repository_folder_name("."), "");

        assert_eq!(parent_directory(r"D:\CodeNomad"), r"D:\");
        assert_eq!(parent_directory(r"D:\work\CodeNomad\"), r"D:\work");
        assert_eq!(parent_directory("a//"), "");
        assert_eq!(parent_directory("a/b//"), "a");
        assert_eq!(
            parent_directory("/Users/alice/work/app/"),
            "/Users/alice/work"
        );
        assert_eq!(parent_directory("/alpha"), "/");
        assert_eq!(parent_directory(r"\\server\share"), r"\\server\share\");
        assert_eq!(parent_directory(r"\\server\share\"), r"\\server\share\");

        assert_eq!(
            suggest_clone_destination(Some(r"D:\work"), "https://github.com/org/demo.git"),
            r"D:\work\demo"
        );
        assert_eq!(
            suggest_clone_destination(Some(r"D:\"), "https://github.com/org/demo.git"),
            r"D:\demo"
        );
        assert_eq!(
            suggest_clone_destination(Some("/Users/alice/work"), "https://github.com/org/demo.git"),
            "/Users/alice/work/demo"
        );
        assert_eq!(
            suggest_clone_destination(None, "https://github.com/org/demo.git"),
            ""
        );
    }

    fn launcher_test_state() -> State {
        let mut s = crate::init();
        s.screen = crate::screen::Screen::Launcher(Box::new(launcher::Launcher::fixture()));
        let mut ui = workspace::Ui::new();
        ui.fixture_ready();
        s.workspace = Some(ui);
        s
    }

    #[test]
    fn clone_loads_persisted_last_clone_parent_from_ui_state_with_expected_precedence() {
        let mut s = launcher_test_state();
        crate::settings::fixture_state(
            &mut s,
            serde_json::json!({
                "lastCloneParent": "/srv/persisted-clones",
                "recentFolders": [
                    { "path": "/Users/alice/work/alpha", "lastAccessed": 5000 }
                ]
            }),
        );
        assert_eq!(
            suggested_clone_parent(&s).as_deref(),
            Some("/srv/persisted-clones")
        );

        // Typing a repository URL uses persisted lastCloneParent over recentFolders.
        set_repository_url_for_test(&mut s, "https://github.com/org/demo.git");
        assert_eq!(
            s.screen.launcher().unwrap().clone.destination_path.text,
            "/srv/persisted-clones/demo"
        );

        // Explicitly browsing a clone parent takes precedence over persisted lastCloneParent.
        choose_clone_parent(&mut s, "/tmp/chosen".to_owned());
        assert_eq!(suggested_clone_parent(&s).as_deref(), Some("/tmp/chosen"));
        assert_eq!(
            s.screen.launcher().unwrap().clone.destination_path.text,
            "/tmp/chosen/demo"
        );

        // Connection reset clears in-memory clone parent state so another server starts clean.
        s.screen
            .launcher_mut()
            .unwrap()
            .clone
            .reset_for_connection_change();
        assert!(
            s.screen
                .launcher()
                .unwrap()
                .clone
                .last_clone_parent
                .is_none()
        );
    }

    #[test]
    fn successful_clone_patches_last_clone_parent_to_ui_state_and_survives_restart() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            sync::{Arc, Mutex},
            thread,
            time::{Duration, Instant},
        };

        let ui_state = Arc::new(Mutex::new(serde_json::json!({
            "lastCloneParent": "/srv/initial-parent",
            "recentFolders": []
        })));
        let patches: Arc<Mutex<Vec<serde_json::Value>>> = Arc::new(Mutex::new(Vec::new()));
        let ui_srv = ui_state.clone();
        let patches_srv = patches.clone();

        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let addr = listener.local_addr().unwrap();
        let _server = thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let ui_srv = ui_srv.clone();
                let patches_srv = patches_srv.clone();
                thread::spawn(move || {
                    let mut stream = stream;
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let Ok(n) = stream.read(&mut chunk) else {
                            break;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        if header_end.is_none()
                            && let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                        {
                            header_end = Some(pos + 4);
                            let headers = String::from_utf8_lossy(&buf[..pos]);
                            for line in headers.lines() {
                                if let Some((k, v)) = line.split_once(':')
                                    && k.trim().eq_ignore_ascii_case("content-length")
                                {
                                    content_len = v.trim().parse().unwrap_or(0);
                                }
                            }
                        }
                        if let Some(end) = header_end
                            && buf.len() >= end + content_len
                        {
                            break;
                        }
                    }
                    let Some(end) = header_end else {
                        return;
                    };
                    let req_line = String::from_utf8_lossy(&buf[..end])
                        .lines()
                        .next()
                        .unwrap_or("")
                        .to_owned();
                    let body_bytes = &buf[end..buf.len().min(end + content_len)];
                    let (status, payload) = if req_line.starts_with("GET /api/meta") {
                        (
                            "200 OK",
                            r#"{"serverId":"srv-clone-persist","apiContract":1,"capabilities":["workspaces","workspace-clone"]}"#.to_owned(),
                        )
                    } else if req_line.starts_with("GET /api/storage/state/ui") {
                        ("200 OK", ui_srv.lock().unwrap().to_string())
                    } else if req_line.starts_with("PATCH /api/storage/state/ui") {
                        let patch: serde_json::Value =
                            serde_json::from_slice(body_bytes).unwrap_or(serde_json::Value::Null);
                        patches_srv.lock().unwrap().push(patch.clone());
                        let mut current = ui_srv.lock().unwrap();
                        if let (Some(dst), Some(src)) = (current.as_object_mut(), patch.as_object())
                        {
                            for (k, v) in src {
                                dst.insert(k.clone(), v.clone());
                            }
                        }
                        ("200 OK", current.to_string())
                    } else if req_line.starts_with("GET /api/storage/config/") {
                        ("200 OK", "{}".to_owned())
                    } else if req_line.starts_with("POST /api/workspaces/clone") {
                        let parsed: serde_json::Value =
                            serde_json::from_slice(body_bytes).unwrap_or(serde_json::Value::Null);
                        let path = parsed["destinationPath"]
                            .as_str()
                            .unwrap_or("/srv/new-parent/demo");
                        (
                            "201 Created",
                            serde_json::json!({ "path": path }).to_string(),
                        )
                    } else {
                        ("200 OK", "[]".to_owned())
                    };
                    let response = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    );
                    let _ = stream.write_all(response.as_bytes());
                });
            }
        });

        let attest_backend = |addr| {
            let backend = Backend::unauthenticated(&format!("http://{addr}/")).unwrap();
            let attest = backend.clone();
            let (done_tx, done_rx) = bounded(1);
            crate::platform::spawn(async move {
                let _ = done_tx.try_send(attest.attest_server().await.is_ok());
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(ok) = done_rx.try_recv() {
                    assert!(ok, "attest_server failed");
                    break;
                }
                assert!(Instant::now() < deadline, "attest_server timeout");
                thread::sleep(Duration::from_millis(5));
            }
            backend
        };
        let backend = attest_backend(addr);

        // First run: loads initial `lastCloneParent` from `/api/storage/state/ui`.
        let mut s = launcher_test_state();
        s.screen.launcher_mut().unwrap().connection = Some(backend.clone());
        crate::settings::connected(&mut s, &backend);
        let mut rt =
            rune::Runtime::new(s, crate::view, (1280.0, 800.0), rune::Env::new(false, 1.0));
        rt.poll = Some(crate::poll);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.frame(0.02);
            if crate::settings::last_clone_parent(&rt.state).as_deref()
                == Some("/srv/initial-parent")
            {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            suggested_clone_parent(&rt.state).as_deref(),
            Some("/srv/initial-parent")
        );

        // Clone into a new parent directory -> patches `/api/storage/state/ui` with `lastCloneParent`.
        rt.update(|s, tx| {
            assert!(open(s, tx));
            if let Some(l) = s.screen.launcher_mut() {
                l.clone.repository_url = TextEdit::new("https://github.com/org/demo.git");
                l.clone.destination_path = TextEdit::new("/srv/new-parent/demo");
                l.clone.destination_edited = true;
            }
            submit(s, tx);
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt.frame(0.02);
            if patches.lock().unwrap().iter().any(|p| {
                p.get("lastCloneParent").and_then(serde_json::Value::as_str)
                    == Some("/srv/new-parent")
            }) {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(
            patches.lock().unwrap().iter().any(|p| {
                p.get("lastCloneParent").and_then(serde_json::Value::as_str)
                    == Some("/srv/new-parent")
            }),
            "successful clone must PATCH /api/storage/state/ui with lastCloneParent: {:?}",
            patches.lock().unwrap()
        );

        // Simulate restart with a fresh State connecting to the same server:
        // the new `lastCloneParent` is loaded back from `/api/storage/state/ui`.
        drop(rt);
        let backend2 = attest_backend(addr);
        let mut restarted = launcher_test_state();
        restarted.screen.launcher_mut().unwrap().connection = Some(backend2.clone());
        crate::settings::connected(&mut restarted, &backend2);
        let mut rt2 = rune::Runtime::new(
            restarted,
            crate::view,
            (1280.0, 800.0),
            rune::Env::new(false, 1.0),
        );
        rt2.poll = Some(crate::poll);
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            rt2.frame(0.02);
            if suggested_clone_parent(&rt2.state).as_deref() == Some("/srv/new-parent") {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            suggested_clone_parent(&rt2.state).as_deref(),
            Some("/srv/new-parent")
        );
    }
}
