//! A folder that does not open, or does not come back, because OpenCode must be updated first.
use super::Launcher;
use crate::{Phase, State, settings, strings};
use codenomad_client::catalog::CreationRefused;
use rune::{El, Tx, col};
use rune_theme_codenomad::{
    Space,
    feedback::inline_error,
    layout::{self, Layout},
    settings as chrome,
};
use std::{error::Error, fmt, rc::Rc};

/// `Launcher::error` while the OpenCode update is what the folder needs.
const KEY: &str = "rune.opencode_update_required";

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
pub(super) fn record(l: &mut Launcher, error: &BoxError) {
    if let Some(outdated) = error.downcast_ref::<Outdated>() {
        l.opencode_update = Some(outdated.clone());
        l.error = Some(KEY);
    }
}

fn refused(l: &Launcher) -> Option<&Outdated> {
    l.opencode_update.as_ref().filter(|_| l.error == Some(KEY))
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
        Some(outdated) => rune_theme_codenomad::catalogue::format(
            strings::locale(),
            KEY,
            &[
                ("version", &outdated.installed),
                ("minimum", &outdated.minimum),
            ],
        ),
        None => strings::t(key).into(),
    }
}

/// The launcher's failure, with the way out when an update is what it needs.
pub(super) fn failure(l: &Launcher, scope: &Rc<()>) -> Option<El> {
    let key = l.error?;
    let failure = inline_error(message(l, key));
    let Some(outdated) = refused(l) else {
        return Some(failure);
    };
    let restoring = outdated.label == "rune.restore_error";
    let settings = chrome::primary_action(
        strings::t("app.launchError.openAdvancedSettings"),
        false,
        crate::screen::action(scope, settings::open_opencode),
    )
    .key("launcher-opencode-update");
    let retry = chrome::secondary_action_tx(
        strings::t("sessionList.loadError.retry"),
        l.pending,
        crate::screen::action_tx(scope, move |s, tx| retry(s, restoring, tx)),
    )
    .key("launcher-opencode-retry");
    Some(
        col()
            .full_width()
            .separate(Space::Xs)
            .child(failure)
            .child(layout::action_row().children([settings, retry])),
    )
}

/// The same notice above a conversation that stayed on screen while its folder was refused.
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

/// Tries again what was refused, once OpenCode has been updated.
fn retry(s: &mut State, restoring: bool, tx: &mut Tx) {
    if !s.screen.is_launcher() {
        crate::retry_connection(s, tx);
    } else if restoring {
        // The restore runs again only for a tab without a failure on screen.
        if let Some(l) = s.screen.launcher_mut() {
            l.error = None;
        }
        crate::workspace::resume(s, tx);
    } else {
        super::open(s, tx);
    }
}
