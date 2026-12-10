//! The connected server's folders in the launcher, for saved servers and for machines whose
//! own folder picker cannot name them (a phone, a browser). Each folder listed fills the folder
//! field, which Open takes.
use super::Launcher;
use crate::{State, strings::t};
use codenomad_client::{Receiver, bounded, folders::Folders};
use rune::{El, Tx, edit::TextEdit, text};
use rune_theme_codenomad::{TextRole, launcher as theme, layout::Layout};
use std::rc::Rc;

#[derive(Default)]
pub(crate) struct Browser {
    open: bool,
    listing: Option<Folders>,
    failed: bool,
    /// The last folder path requested (`None` = server root).
    requested: Option<String>,
    /// The listing asked for: the connection it was asked of, whether it named a folder, and
    /// its answer.
    load: Option<(u64, bool, Receiver<Option<Folders>>)>,
}

impl Browser {
    pub(super) fn is_open(&self) -> bool {
        self.open
    }

    pub(super) fn is_loading(&self) -> bool {
        self.load.is_some()
    }

    pub(super) fn failed(&self) -> bool {
        self.failed
    }

    pub(super) fn requested_non_root(&self) -> bool {
        self.requested.is_some()
    }

    pub(super) fn listing(&self) -> Option<&Folders> {
        self.listing.as_ref()
    }

    pub(super) fn is_drives_path(&self, trimmed: &str) -> bool {
        self.listing
            .as_ref()
            .is_some_and(|listing| listing.absolute.is_none() && trimmed == listing.current)
    }
}

/// Browse where this machine has no folder picker: shows the server's folders, from the one
/// typed in the field when the server lists it, and hides them again.
pub(super) fn open_at_root(l: &mut Launcher) {
    l.folders.open = true;
    list(l, None);
}

pub(super) fn retry(s: &mut State, _: &mut Tx) {
    if let Some(l) = s.screen.launcher_mut() {
        let target = l.folders.requested.clone();
        l.folders.open = true;
        list(l, target);
    }
}

pub(super) fn go_to_root(s: &mut State, _: &mut Tx) {
    if let Some(l) = s.screen.launcher_mut() {
        l.folders.open = true;
        list(l, None);
    }
}

pub(super) fn toggle(s: &mut State) {
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if std::mem::take(&mut l.folders).open {
        return;
    }
    l.folders.open = true;
    let typed = l.folder.text.trim();
    let start = (!typed.is_empty()).then(|| typed.to_owned());
    list(l, start);
}

fn list(l: &mut Launcher, path: Option<String>) {
    let Some(backend) = l.connection.clone() else {
        return;
    };
    let (out, input) = bounded(1);
    let wake = l.wake.clone();
    l.folders.failed = false;
    l.folders.requested = path.clone();
    // A listing still on its way is dropped with its receiver: the last one asked for wins.
    l.folders.load = Some((l.connection_generation, path.is_some(), input));
    crate::platform::spawn(async move {
        if let Some(result) =
            codenomad_client::runtime::until_closed(&out, backend.folders(path.as_deref())).await
            && out.send(result.ok()).await.is_ok()
        {
            wake();
        }
    });
}

pub(super) fn poll(s: &mut State) -> bool {
    let Some(l) = s.screen.launcher_mut() else {
        return false;
    };
    let Some((generation, named, answer)) = &l.folders.load else {
        return false;
    };
    let Ok(listing) = answer.try_recv() else {
        return false;
    };
    let (generation, named) = (*generation, *named);
    l.folders.load = None;
    if generation != l.connection_generation {
        l.folders = Browser::default();
        return true;
    }
    match listing {
        Some(listing) => {
            if let Some(path) = &listing.absolute {
                l.folder = TextEdit::new(path);
            } else {
                l.folder = TextEdit::default();
            }
            l.folders.listing = Some(listing);
        }
        // The folder typed in the field isn't one the server lists: start from its own.
        None if named && l.folders.listing.is_none() => list(l, None),
        None => l.folders.failed = true,
    }
    true
}

fn nav_action(scope: &Rc<()>, path: String) -> impl Fn(&mut State, &mut Tx) + 'static {
    crate::screen::action_tx(scope, move |s: &mut State, _| {
        if let Some(l) = s.screen.launcher_mut() {
            list(l, Some(path.clone()));
        }
    })
}

/// Left-aligned folder rows for a connected saved server inside the Browse card.
pub(super) fn remote_rows(l: &Launcher, scope: &Rc<()>, busy: bool) -> Vec<El> {
    let Some(listing) = &l.folders.listing else {
        return Vec::new();
    };
    let busy = busy || l.folders.load.is_some();
    let mut rows = Vec::new();
    if let Some(parent) = &listing.parent {
        rows.push(theme::browse_row(
            "folder-parent",
            &theme::ARROW_UP,
            t("directoryBrowser.goToParent"),
            None,
            None,
            busy,
            nav_action(scope, parent.clone()),
        ));
    }
    if listing.folders.is_empty() {
        rows.push(
            rune_theme_codenomad::feedback::EmptyState::row(t("directoryBrowser.noFolders"))
                .build(),
        );
    }
    for (index, folder) in listing.folders.iter().enumerate() {
        rows.push(theme::folder_row(
            &format!("folder-{index}"),
            &folder.name,
            Some(folder.path.clone()),
            busy,
            nav_action(scope, folder.path.clone()),
        ));
    }
    rows
}

/// The browser's rows under the launcher's folder actions (non-saved-server fallback);
/// none while it is closed.
pub(super) fn rows(l: &Launcher, scope: &Rc<()>, busy: bool) -> Vec<El> {
    let browser = &l.folders;
    if !browser.open {
        return Vec::new();
    }
    let busy = busy || browser.load.is_some();
    // The folder being listed, by its name: the field above shows the start of its path.
    let title = match browser.listing.as_ref().and_then(|l| l.absolute.as_deref()) {
        Some(path) => text(codenomad_client::server_path_basename(path)).literal_direction(),
        None => text(t("directoryBrowser.goTo")),
    };
    let mut rows = vec![theme::folder_current_heading(
        title.text_role(TextRole::Title).key("folder-current"),
    )];
    if browser.failed {
        rows.push(theme::remote_error(t(
            "directoryBrowser.load.errorFallback",
        )));
    }
    let Some(listing) = &browser.listing else {
        if browser.load.is_some() {
            rows.push(theme::remote_loading(t("directoryBrowser.loadingFolders")));
        }
        return rows;
    };
    if let Some(parent) = &listing.parent {
        rows.push(theme::browse_row(
            "folder-parent",
            &theme::ARROW_UP,
            t("directoryBrowser.goToParent"),
            None,
            None,
            busy,
            nav_action(scope, parent.clone()),
        ));
    }
    if let Some(home) = listing
        .home
        .as_ref()
        .filter(|home| listing.absolute.as_ref() != Some(home))
    {
        rows.push(theme::browse_row(
            "folder-home",
            &theme::FOLDER,
            t("directoryBrowser.goToHome"),
            None,
            None,
            busy,
            nav_action(scope, home.clone()),
        ));
    }
    if listing.folders.is_empty() {
        rows.push(
            rune_theme_codenomad::feedback::EmptyState::row(t("directoryBrowser.noFolders"))
                .build(),
        );
    }
    for (index, folder) in listing.folders.iter().enumerate() {
        rows.push(theme::folder_row(
            &format!("folder-{index}"),
            &folder.name,
            Some(folder.path.clone()),
            busy,
            nav_action(scope, folder.path.clone()),
        ));
    }
    rows
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
