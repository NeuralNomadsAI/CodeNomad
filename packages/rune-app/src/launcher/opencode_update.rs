//! A folder that does not open because OpenCode must be updated first.
use super::Launcher;
use crate::{State, settings, strings};
use codenomad_client::catalog::CreationRefused;
use rune::{El, col};
use rune_theme_codenomad::{Space, feedback::inline_error, layout::Layout, settings as chrome};
use std::{error::Error, fmt, rc::Rc};

/// `Launcher::error` while the OpenCode update is what the folder needs.
const KEY: &str = "rune.opencode_update_required";

type BoxError = Box<dyn Error + Send + Sync>;

/// A failed job's label, with the installed and minimum OpenCode releases that caused it.
#[derive(Debug)]
struct Outdated(&'static str, (String, String));

impl fmt::Display for Outdated {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}
impl Error for Outdated {}

/// What a failed job reports: its label, and nothing of the error but an OpenCode refusal.
pub(super) fn job_error(label: &'static str, error: BoxError) -> BoxError {
    match error
        .downcast_ref::<CreationRefused>()
        .and_then(|refused| refused.opencode_update.clone())
    {
        Some(versions) => Box::new(Outdated(label, versions)),
        None => label.into(),
    }
}

/// Makes the update the launcher's failure when the job failed for that reason.
pub(super) fn record(l: &mut Launcher, error: &BoxError) {
    if let Some(Outdated(_, versions)) = error.downcast_ref() {
        l.opencode_update = Some(versions.clone());
        l.error = Some(KEY);
    }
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
    match &l.opencode_update {
        Some((installed, minimum)) if l.error == Some(KEY) => {
            rune_theme_codenomad::catalogue::format(
                strings::locale(),
                KEY,
                &[("version", installed), ("minimum", minimum)],
            )
        }
        _ => strings::t(key).into(),
    }
}

/// The launcher's failure, with the way to the update when that is what it needs.
pub(super) fn failure(l: &Launcher, scope: &Rc<()>) -> Option<El> {
    let key = l.error?;
    let failure = inline_error(message(l, key));
    if key != KEY {
        return Some(failure);
    }
    let settings = chrome::primary_action(
        strings::t("app.launchError.openAdvancedSettings"),
        false,
        crate::screen::action(scope, settings::open_opencode),
    )
    .key("launcher-opencode-update");
    Some(
        col()
            .full_width()
            .separate(Space::Xs)
            .child(failure)
            .child(settings),
    )
}
