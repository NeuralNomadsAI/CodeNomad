//! A folder that does not open, or does not come back, because OpenCode must be updated first.
//! While the refusal shows, the shared service is watched: the folder is tried again, once, as soon
//! as it can open.
use super::Launcher;
use crate::{Phase, State, backend::Backend, platform, settings, strings};
use codenomad_client::{Receiver, bounded, catalog::CreationRefused};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    feedback::inline_error,
    layout::{self, Layout},
    settings as chrome,
};
use std::{error::Error, fmt, rc::Rc, time::Duration};

/// `Launcher::error` while the OpenCode update is what the folder needs.
const KEY: &str = "rune.opencode_update_required";
const WATCH: Duration = Duration::from_secs(2);
/// Reads in a row that find nothing running before the folder is tried anyway: more than a restart.
const STOPPED_READS: u8 = 5;

type BoxError = Box<dyn Error + Send + Sync>;

/// A failed job's label, with the installed and minimum OpenCode releases that caused it.
#[derive(Clone, Debug)]
pub(super) struct Outdated {
    label: &'static str,
    installed: String,
    minimum: String,
}

impl fmt::Display for Outdated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label)
    }
}
impl Error for Outdated {}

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
    outdated: Outdated,
    refused: Refused,
    service: settings::Service,
    watch: Option<Receiver<settings::Service>>,
    restart: Option<Receiver<Option<settings::Service>>>,
    restart_failed: bool,
    /// Already tried again by itself: a second refusal waits for Retry.
    retried: bool,
}

/// What a failed job reports: its label, and nothing of the error but an OpenCode refusal.
pub(super) fn job_error(label: &'static str, error: BoxError) -> BoxError {
    match error
        .downcast_ref::<CreationRefused>()
        .and_then(|refused| refused.opencode_update.clone())
    {
        Some((installed, minimum)) => Box::new(Outdated {
            label,
            installed,
            minimum,
        }),
        None => label.into(),
    }
}

/// Makes the update the launcher's failure when the job failed for that reason.
pub(super) fn record(l: &mut Launcher, error: &BoxError, temporary: bool) {
    let Some(outdated) = error.downcast_ref::<Outdated>() else {
        return;
    };
    let refused = if outdated.label == "rune.restore_error" {
        Refused::Restore
    } else if temporary {
        Refused::Temporary
    } else {
        Refused::Folder(l.folder.text.clone())
    };
    l.opencode_update = Some(Refusal {
        outdated: outdated.clone(),
        refused,
        service: settings::Service::Update,
        watch: l
            .connection
            .clone()
            .map(|backend| watch(backend, l.wake.clone())),
        restart: None,
        restart_failed: false,
        retried: l.opencode_update.as_ref().is_some_and(|last| last.retried),
    });
    l.error = Some(KEY);
}

/// Reports each change of the shared service until the refusal is dropped.
fn watch(backend: Backend, wake: rune::Waker) -> Receiver<settings::Service> {
    let (out, input) = bounded(1);
    platform::spawn(async move {
        let (mut last, mut stopped) = (None, 0);
        while !out.is_closed() {
            let seen = match settings::read_service(&backend).await {
                Some(settings::Service::Stopped) => {
                    stopped += 1;
                    (stopped >= STOPPED_READS).then_some(settings::Service::Ready)
                }
                seen => {
                    stopped = 0;
                    seen
                }
            };
            if let Some(seen) = seen.filter(|seen| last.as_ref() != Some(seen)) {
                if out.send(seen.clone()).await.is_err() {
                    return;
                }
                last = Some(seen);
                wake();
            }
            platform::sleep(WATCH).await;
        }
    });
    input
}

pub(super) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let free = !s.status_permissions.writing() && crate::workspace::input_ready(s);
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    if l.error != Some(KEY) {
        // Kept while a retry is out, so that a second refusal is not retried again by itself.
        if !l.pending {
            l.opencode_update = None;
        }
        return false;
    }
    let pending = l.pending;
    let Some(refusal) = &mut l.opencode_update else {
        return false;
    };
    let changed = refusal.receive();
    // Not while its own Restart is still out.
    let wait = refusal.retried || refusal.restart.is_some() || pending || !free;
    if refusal.service != settings::Service::Ready || wait {
        return changed;
    }
    refusal.retried = true;
    let refused = refusal.refused.clone();
    retry(s, refused, tx);
    true
}

impl Refusal {
    fn receive(&mut self) -> bool {
        let mut changed = false;
        if let Some(seen) = self.watch.as_ref().and_then(|watch| watch.try_recv().ok()) {
            self.service = seen;
            changed = true;
        }
        let Some(reply) = &self.restart else {
            return changed;
        };
        let result = match reply.try_recv() {
            Ok(result) => result,
            Err(_) if reply.is_closed() => None,
            Err(_) => return changed,
        };
        self.restart = None;
        self.restart_failed = result.is_none();
        if let Some(service) = result {
            self.service = service;
        }
        true
    }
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

/// The launcher's failure as a sentence.
fn message(l: &Launcher, key: &'static str) -> String {
    match refused(l) {
        Some(refusal) => rune_theme_codenomad::catalogue::format(
            strings::locale(),
            KEY,
            &[
                ("version", &refusal.outdated.installed),
                ("minimum", &refusal.outdated.minimum),
            ],
        ),
        None => strings::t(key).into(),
    }
}

/// The launcher's failure, with the way out when OpenCode is what it needs.
pub(super) fn failure(l: &Launcher, scope: &Rc<()>) -> Option<El> {
    let key = l.error?;
    let Some(refusal) = refused(l) else {
        return Some(inline_error(message(l, key)));
    };
    let notice = col().full_width().separate(Space::Xs);
    if let settings::Service::Restart(version) = &refusal.service {
        return Some(restart_notice(notice, refusal, version, scope));
    }
    let settings = chrome::primary_action(
        strings::t("app.launchError.openAdvancedSettings"),
        false,
        crate::screen::action(scope, settings::open_opencode),
    )
    .key("launcher-opencode-update");
    let again = refusal.refused.clone();
    let retry = chrome::secondary_action_tx(
        strings::t("sessionList.loadError.retry"),
        l.pending,
        crate::screen::action_tx(scope, move |s, tx| retry(s, again.clone(), tx)),
    )
    .key("launcher-opencode-retry");
    Some(
        notice.child(inline_error(message(l, key))).child(
            layout::action_row()
                .key("launcher-opencode-actions")
                .children([settings, retry]),
        ),
    )
}

/// The update is installed: what is left is the Restart of Settings, with its warning.
fn restart_notice(notice: El, refusal: &Refusal, version: &str, scope: &Rc<()>) -> El {
    let restarting = refusal.restart.is_some();
    let installed = rune_theme_codenomad::catalogue::format(
        strings::locale(),
        "rune.opencode_installed",
        &[("version", version)],
    );
    let line = |value: String| {
        text(value)
            .text_role(TextRole::Small)
            .full_width()
            .wrap()
            .role("status")
    };
    let mut notice = notice
        .child(line(installed).key("launcher-opencode-installed"))
        .child(
            line(strings::t("settings.opencode.setup.restartRequired").into())
                .key("launcher-opencode-warning"),
        );
    if restarting {
        notice = notice.child(
            line(strings::t("settings.opencode.setup.progress.restart").into())
                .key("launcher-opencode-progress"),
        );
    } else if refusal.restart_failed {
        notice = notice.child(
            inline_error(strings::t("settings.opencode.setup.actionFailed"))
                .key("launcher-opencode-failed"),
        );
    }
    let button = chrome::primary_action(
        strings::t("settings.opencode.setup.restart"),
        restarting,
        crate::screen::action(scope, restart),
    )
    .key("launcher-opencode-restart");
    notice.child(
        layout::action_row()
            .key("launcher-opencode-actions")
            .child(button),
    )
}

fn restart(s: &mut State) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let (Some(backend), Some(refusal)) = (l.connection.clone(), l.opencode_update.as_mut()) else {
        return;
    };
    if refusal.restart.is_some() {
        return;
    }
    let (out, reply) = bounded(1);
    refusal.restart = Some(reply);
    refusal.restart_failed = false;
    let wake = l.wake.clone();
    platform::spawn(async move {
        if out
            .send(settings::restart_service(&backend).await)
            .await
            .is_ok()
        {
            wake();
        }
    });
}

/// The same notice with a conversation that stayed on screen while its folder was refused.
pub(crate) fn above_conversation(s: &State) -> Option<El> {
    let failed = s.phase == Phase::Failed;
    #[cfg(target_arch = "wasm32")]
    let failed = failed || s.phase == Phase::RestoreFailed;
    let l = s
        .screen
        .launcher()
        .filter(|l| failed && refused(l).is_some())?;
    failure(l, &s.input_scope)
}

/// Tries again what was refused.
fn retry(s: &mut State, refused: Refused, tx: &mut Tx) {
    if !s.screen.is_launcher() {
        crate::retry_connection(s, tx);
        return;
    }
    let clear = |s: &mut State| {
        if let Some(l) = s.screen.launcher_mut() {
            l.error = None;
        }
    };
    match refused {
        // The restore runs again only for a tab without a failure on screen.
        Refused::Restore => {
            clear(s);
            crate::workspace::resume(s, tx);
        }
        Refused::Temporary => {
            clear(s);
            let create = s.temporary.create_fn();
            create(s, tx);
        }
        Refused::Folder(folder) => super::projects::open_path(s, folder, tx),
    }
}
