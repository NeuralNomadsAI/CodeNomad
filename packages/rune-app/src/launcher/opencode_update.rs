//! A folder that does not open, or does not come back, because OpenCode must be installed or updated
//! first. While the refusal shows, the shared service is read again each time it can have changed, and
//! the folder is tried again once OpenCode is installed, or once the running service is seen going from
//! too old to recent enough.
use super::Launcher;
use crate::{Phase, State, backend::Backend, platform, settings, strings};
use codenomad_client::{
    Receiver, Sender, TryRecvError, bounded,
    catalog::{CreationRefused, RefusedOpenCode},
    settings::servers::RemoteAdmissionError,
};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue,
    feedback::inline_error,
    layout::{self, Layout},
    settings as chrome,
};
use std::{error::Error, fmt, rc::Rc};

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

/// `Launcher::error` while OpenCode is what the folder needs.
const KEY: &str = "rune.opencode_update_required";

type BoxError = Box<dyn Error + Send + Sync>;

/// A status read on its way: dropping it stops the request.
type Read = (Sender<()>, Receiver<settings::Service>);

/// A failed job's label, with the OpenCode refusal that caused it.
#[derive(Clone, Debug)]
pub(super) struct NeedsOpenCode {
    label: &'static str,
    opencode: RefusedOpenCode,
}

impl fmt::Display for NeedsOpenCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label)
    }
}
impl Error for NeedsOpenCode {}

/// What was refused.
#[derive(Clone)]
enum Refused {
    /// The active tab's saved folder.
    Restore,
    /// A new temporary tab, whose folder the refused job already removed.
    Temporary,
    Folder(String),
}

pub(super) struct Refusal {
    refused: Refused,
    /// The shared service as last read: by the refusal itself, then by each status.
    service: settings::Service,
    /// The service was read missing or too old, and no retry has followed that yet.
    behind: bool,
    /// OpenCode was read missing: once installed, opening the folder starts it.
    missing: bool,
    read: Option<Read>,
    restart: Option<settings::Restart>,
    restart_failed: bool,
    /// Settings at the last step: whether they were open, and their ended OpenCode actions.
    settings: Option<(bool, u64)>,
}

impl Refusal {
    fn saw(&mut self, service: settings::Service) {
        self.behind |= service.is_behind();
        self.missing |= service == settings::Service::Missing;
        self.service = service;
    }
}

/// What a failed job reports: its label, and nothing of the error but an OpenCode refusal.
pub(super) fn job_error(label: &'static str, error: BoxError) -> BoxError {
    match error
        .downcast_ref::<CreationRefused>()
        .and_then(|refused| refused.opencode.clone())
    {
        Some(opencode) => Box::new(NeedsOpenCode { label, opencode }),
        None => label.into(),
    }
}

/// Makes OpenCode the launcher's failure when the job failed for that reason.
pub(super) fn record(l: &mut Launcher, error: &BoxError, temporary: bool) {
    let Some(needs) = error.downcast_ref::<NeedsOpenCode>() else {
        return;
    };
    let refused = if needs.label == "rune.restore_error" {
        Refused::Restore
    } else if temporary {
        Refused::Temporary
    } else {
        Refused::Folder(l.folder.text.clone())
    };
    l.error = Some(KEY);
    // A Restart still out keeps the notice as it is: only its answer changes it.
    if let Some(last) = l.opencode_update.as_mut().filter(|r| r.restart.is_some()) {
        last.refused = refused;
        return;
    }
    let service = match needs.opencode.clone() {
        RefusedOpenCode::Missing => settings::Service::Missing,
        RefusedOpenCode::Outdated {
            installed: version,
            minimum: Some(minimum),
        } => settings::Service::Outdated {
            version,
            minimum,
            running: false,
        },
        RefusedOpenCode::Outdated { minimum: None, .. } => settings::Service::Unusable {
            said: "settings.opencode.setup.update_required",
            running: false,
        },
    };
    l.opencode_update = Some(Refusal {
        refused,
        service,
        behind: false,
        missing: false,
        read: None,
        restart: None,
        restart_failed: false,
        settings: None,
    });
}

fn read(backend: Backend, wake: rune::Waker) -> Read {
    let (out, input) = bounded(1);
    let (cancel, cancelled) = bounded(1);
    platform::spawn(async move {
        let request = settings::read_service(&backend);
        if let Some(Some(service)) = platform::reads::cancellable(&cancelled, request).await
            && out.send(service).await.is_ok()
        {
            wake();
        }
    });
    (cancel, input)
}

/// Whether the notice is on screen: a saved server's card shows it only in its inline panel.
fn shown(s: &State) -> bool {
    if !s.screen.is_launcher() {
        return failed_screen(s);
    }
    s.screen
        .launcher()
        .is_some_and(|l| l.saved_server.is_none() || super::view::needs_inline_panel(l))
}

/// Reads the service for the refusal on screen. A newer read replaces one still out.
pub(crate) fn reread(s: &mut State) {
    if !shown(s) {
        return;
    }
    let Some(l) = s.screen.launcher_mut().filter(|l| l.error == Some(KEY)) else {
        return;
    };
    let (backend, wake) = (l.connection.clone(), l.wake.clone());
    if let (Some(backend), Some(refusal)) = (backend, l.opencode_update.as_mut())
        && refusal.restart.is_none()
    {
        refusal.read = Some(read(backend, wake));
    }
}
/// Takes in the status read and the Restart's answer.
fn receive(s: &mut State) -> bool {
    let Some(refusal) = s
        .screen
        .launcher_mut()
        .and_then(|l| l.opencode_update.as_mut())
    else {
        return false;
    };
    let mut changed = false;
    match refusal.read.as_ref().map(|(_, input)| input.try_recv()) {
        Some(Ok(service)) => {
            refusal.read = None;
            refusal.saw(service);
            if refusal.restart.is_none() {
                s.settings.shared.borrow_mut().refusal_restart_unconfirmed = false;
            }
            changed = true;
        }
        Some(Err(TryRecvError::Closed)) => refusal.read = None,
        Some(Err(TryRecvError::Empty)) | None => {}
    }
    let Some(outcome) = refusal
        .restart
        .as_ref()
        .and_then(settings::Restart::outcome)
    else {
        return changed;
    };
    refusal.restart = None;
    match outcome {
        settings::Restarted::Done(Some(service)) => {
            // A read sent before the answer is older than it.
            refusal.read = None;
            refusal.saw(service);
            s.settings.shared.borrow_mut().refusal_restart_unconfirmed = false;
        }
        // The server answered, and reports an error.
        settings::Restarted::Done(None) => {
            s.settings.shared.borrow_mut().refusal_restart_unconfirmed = false;
            refusal.restart_failed = true;
            reread(s);
        }
        settings::Restarted::Relay(RemoteAdmissionError::Unauthorized) => {
            if let Some(backend) = s.screen.launcher().and_then(|l| l.connection.clone()) {
                settings::authentication_required(s, &backend);
            }
        }
        settings::Restarted::Relay(_) | settings::Restarted::Failed => {
            refusal.restart_failed = true;
            reread(s);
        }
    }
    true
}

/// The restored conversation stayed on screen, under its failure.
fn failed_screen(s: &State) -> bool {
    let failed = s.phase == Phase::Failed;
    #[cfg(target_arch = "wasm32")]
    let failed = failed || s.phase == Phase::RestoreFailed;
    failed
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    if s.screen.launcher().is_none_or(|l| l.error != Some(KEY)) {
        // Kept while its own retry is out.
        let out = s.temporary.in_flight();
        if let Some(l) = s.screen.launcher_mut()
            && !l.pending
            && !out
            && l.opencode_update.take().is_some()
        {
            s.settings.shared.borrow_mut().refusal_restart_unconfirmed = false;
        }
        return false;
    }
    let seen = (
        settings::is_preferences_open(s),
        s.settings.shared.borrow().opencode_actions,
    );
    let moved = s
        .screen
        .launcher_mut()
        .and_then(|l| l.opencode_update.as_mut())
        .and_then(|refusal| refusal.settings.replace(seen))
        .is_some_and(|(open, actions)| (open && !seen.0) || actions != seen.1);
    if moved {
        reread(s);
    }
    let changed = receive(s);
    // Under a conversation, a retry reconnects: it needs the failed screen and no send pending.
    let free = !s.status_permissions.writing()
        && crate::workspace::input_ready(s)
        && !s.temporary.in_flight()
        && shown(s)
        && (s.screen.is_launcher() || !s.composer.pending());
    let Some(l) = s.screen.launcher_mut() else {
        return changed;
    };
    let pending = l.pending;
    let Some(refusal) = &mut l.opencode_update else {
        return changed;
    };
    let ready = match refusal.service {
        settings::Service::Ready(_) => true,
        settings::Service::Stopped(_) => refusal.missing,
        _ => false,
    };
    if !(free && !pending && ready && refusal.behind && refusal.restart.is_none()) {
        return changed;
    }
    refusal.behind = false;
    let refused = refusal.refused.clone();
    retry(s, refused, tx);
    true
}

fn refused(l: &Launcher) -> Option<&Refusal> {
    l.opencode_update.as_ref().filter(|_| l.error == Some(KEY))
}

pub(super) fn is_refused(l: &Launcher) -> bool {
    refused(l).is_some()
}

/// What the notification of a failed job says.
pub(super) fn announcement(s: &State, key: &'static str) -> String {
    match s.screen.launcher() {
        Some(l) => message(l, key),
        None => strings::t(key).into(),
    }
}

/// The launcher's failure as a sentence: for a refusal, what was last read.
fn message(l: &Launcher, key: &'static str) -> String {
    let Some(refusal) = refused(l) else {
        return strings::t(key).into();
    };
    let format = |name, params: &[(&str, &str)]| catalogue::format(strings::locale(), name, params);
    match &refusal.service {
        settings::Service::Missing => strings::t("settings.opencode.setup.missing").into(),
        settings::Service::Outdated {
            version, minimum, ..
        } => format(KEY, &[("version", version), ("minimum", minimum)]),
        settings::Service::Unusable { said, .. } => strings::t(said).into(),
        settings::Service::Restart { version, .. }
        | settings::Service::Stopped(version)
        | settings::Service::Ready(version) => {
            format("rune.opencode_installed", &[("version", version)])
        }
    }
}

impl Launcher {
    /// Starts the local server again after a failed start.
    fn retry_boot(&mut self) {
        if self.pending || self.connection.is_some() {
            return;
        }
        self.boot = crate::platform::start_local(self.wake.clone(), true);
        if self.boot.is_some() {
            self.pending = true;
            self.error = None;
        }
    }
}

/// The launcher's failure, with the way out when OpenCode is what it needs.
pub(super) fn failure(l: &Launcher, scope: &Rc<()>) -> Option<El> {
    let key = l.error?;
    let Some(refusal) = refused(l) else {
        let error = inline_error(message(l, key));
        if key != "rune.local_server_error" {
            return Some(error);
        }
        let retry = chrome::secondary_action(
            strings::t("sessionList.loadError.retry"),
            l.pending,
            crate::screen::action(scope, |s| {
                if let Some(l) = s.screen.launcher_mut() {
                    l.retry_boot();
                }
            }),
        );
        return Some(
            col()
                .full_width()
                .separate(Space::Xs)
                .child(error)
                .child(retry.key("launcher-server-retry")),
        );
    };
    let line = |value: String| {
        text(value)
            .text_role(TextRole::Small)
            .full_width()
            .wrap()
            .role("status")
    };
    let state = match refusal.service {
        settings::Service::Missing
        | settings::Service::Outdated { .. }
        | settings::Service::Unusable { .. } => inline_error(message(l, key)),
        _ => line(message(l, key)),
    };
    let mut notice = col()
        .full_width()
        .separate(Space::Xs)
        .child(state.key("launcher-opencode-state"));
    if matches!(refusal.service, settings::Service::Restart { .. }) {
        let warning = line(strings::t("settings.opencode.setup.restartRequired").into());
        notice = notice.child(warning.key("launcher-opencode-warning"));
    }
    let restarting = refusal.restart.is_some();
    if restarting {
        let progress = line(strings::t("settings.opencode.setup.progress.restart").into());
        notice = notice.child(progress.key("launcher-opencode-progress"));
    } else if refusal.restart_failed {
        let failed = inline_error(strings::t("settings.opencode.setup.actionFailed"));
        notice = notice.child(failed.key("launcher-opencode-failed"));
    }
    let again = refusal.refused.clone();
    let retry = chrome::secondary_action_tx(
        strings::t("sessionList.loadError.retry"),
        l.pending,
        crate::screen::action_tx(scope, move |s, tx| retry(s, again.clone(), tx)),
    )
    .key("launcher-opencode-retry");
    let actions = match refusal.service {
        settings::Service::Restart {
            restartable: true, ..
        } => vec![
            chrome::primary_action(
                strings::t("settings.opencode.setup.restart"),
                restarting,
                crate::screen::action(scope, restart),
            )
            .key("launcher-opencode-restart"),
        ],
        settings::Service::Missing
        | settings::Service::Outdated { .. }
        | settings::Service::Unusable { .. }
        | settings::Service::Restart { .. } => vec![
            chrome::primary_action(
                strings::t("app.launchError.openAdvancedSettings"),
                false,
                crate::screen::action(scope, settings::open_opencode),
            )
            .key("launcher-opencode-update"),
            retry,
        ],
        // Opening the folder starts a stopped service.
        settings::Service::Stopped(_) | settings::Service::Ready(_) => vec![retry],
    };
    Some(
        notice.child(
            layout::action_row()
                .key("launcher-opencode-actions")
                .children(actions),
        ),
    )
}

fn restart(s: &mut State) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let wake = l.wake.clone();
    let (Some(backend), Some(refusal)) = (l.connection.clone(), l.opencode_update.as_mut()) else {
        return;
    };
    if refusal.restart.is_some() {
        return;
    }
    // A read still out describes the service from before the Restart.
    refusal.read = None;
    refusal.restart = Some(settings::Restart::start(backend, wake));
    refusal.restart_failed = false;
    s.settings.shared.borrow_mut().refusal_restart_unconfirmed = true;
}

/// The same notice with a conversation that stayed on screen while its folder was refused.
pub(crate) fn above_conversation(s: &State) -> Option<El> {
    let l = s
        .screen
        .launcher()
        .filter(|l| failed_screen(s) && refused(l).is_some())?;
    failure(l, &s.input_scope)
}

/// Tries again what was refused.
fn retry(s: &mut State, refused: Refused, tx: &mut Tx) {
    if !s.screen.is_launcher() {
        crate::retry_connection(s, tx);
        return;
    }
    // The restore runs again only for a tab without a failure on screen.
    if let Some(l) = s.screen.launcher_mut() {
        l.error = None;
    }
    match refused {
        Refused::Restore => crate::workspace::resume(s, tx),
        Refused::Temporary => {
            let create = s.temporary.create_fn();
            create(s, tx);
        }
        Refused::Folder(folder) => super::projects::open_path(s, folder, tx),
    }
    // Nothing went out: the notice stays what there is to click.
    let out = s.temporary.in_flight();
    if let Some(l) = s.screen.launcher_mut()
        && l.error.is_none()
        && !l.pending
        && !out
    {
        l.error = Some(KEY);
    }
}
