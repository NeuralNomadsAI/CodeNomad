//! Instance disconnected modal (`packages/ui/src/components/instance-disconnected-modal.tsx`).
use crate::{
    State, screen,
    strings::{locale, t, with_locale},
    workspace,
};
use rune::{El, Key, KeyEvent, Mods, Tx};
use rune_theme_codenomad::{catalogue, launcher::dialogs};
use std::rc::Rc;

#[derive(Clone)]
struct DisconnectedInstance {
    workspace_id: String,
    tab_key: Option<String>,
    folder: Option<String>,
    reason: Option<String>,
    scope: Rc<()>,
}

#[derive(Default)]
pub(crate) struct DisconnectedState {
    active: Option<DisconnectedInstance>,
}

impl DisconnectedState {
    pub(crate) fn clear(&mut self) {
        self.active = None;
    }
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

pub(crate) fn is_open(s: &State) -> bool {
    s.screen.launcher().is_some_and(|l| {
        l.disconnected
            .active
            .as_ref()
            .is_some_and(|entry| s.current_scope(&entry.scope))
    })
}

pub(crate) fn show(
    s: &mut State,
    workspace_id: String,
    tab_key: Option<String>,
    folder: Option<String>,
    reason: Option<String>,
    tx: &mut Tx,
) {
    let scope = s.input_scope.clone();
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    l.disconnected.active = Some(DisconnectedInstance {
        workspace_id,
        tab_key,
        folder: folder.filter(|f| !f.trim().is_empty()),
        reason: reason.filter(|r| !r.trim().is_empty()),
        scope,
    });
    tx.focus_when_shown(dialogs::DISCONNECTED_CLOSE_BUTTON, true);
    tx.instant();
}

pub(crate) fn clear_for_workspace(s: &mut State, workspace_id: &str) {
    if let Some(l) = s.screen.launcher_mut()
        && l.disconnected
            .active
            .as_ref()
            .is_some_and(|entry| entry.workspace_id == workspace_id)
    {
        l.disconnected.active = None;
    }
}

pub(crate) fn close_instance(s: &mut State, tx: &mut Tx) {
    let Some(entry) = s
        .screen
        .launcher_mut()
        .and_then(|l| l.disconnected.active.take())
    else {
        return;
    };
    let target_tab = entry.tab_key.or_else(|| {
        entry
            .folder
            .as_deref()
            .and_then(|folder| workspace::open_tab_for_folder(s, folder))
    });
    if let Some(tab_key) = target_tab {
        workspace::close_ordinary(s, &tab_key, tx);
    }
    tx.instant();
}

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !is_open(s) || blocked_by_higher_modal(s) {
        return false;
    }
    if event.key == Key::Enter && event.mods == Mods::default() {
        if !tx.key_repeat() {
            close_instance(s, tx);
        }
        return true;
    }
    // Like Solid's modal InstanceDisconnectedModal, consume Escape while open so the user
    // explicitly closes the unreachable instance tab.
    event.key == Key::Escape && event.mods == Mods::default()
}

pub(crate) fn overlay(s: &State, viewport: (f32, f32)) -> Option<El> {
    if !is_open(s) || blocked_by_higher_modal(s) {
        return None;
    }
    let entry = s.screen.launcher()?.disconnected.active.as_ref()?;
    let scope = entry.scope.clone();
    let render_locale = locale();
    let folder_label = entry
        .folder
        .as_deref()
        .unwrap_or_else(|| t("instanceDisconnected.folderFallback"));
    let reason_label = entry
        .reason
        .as_deref()
        .unwrap_or_else(|| t("instanceDisconnected.reasonFallback"));
    let description = catalogue::format(
        render_locale,
        "instanceDisconnected.description",
        &[("folder", folder_label)],
    );
    let folder_detail = entry
        .folder
        .as_deref()
        .map(|folder| (t("instanceDisconnected.details.folderLabel"), folder));
    let key_scope = scope.clone();
    Some(dialogs::disconnected_dialog(
        t("instanceDisconnected.title"),
        &description,
        t("instanceDisconnected.details.title"),
        reason_label,
        folder_detail,
        t("instanceDisconnected.actions.closeInstance"),
        viewport,
        move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && with_locale(render_locale, || handle_key(s, event, tx))
        },
        screen::action_tx(&scope, move |s, tx| {
            with_locale(render_locale, || close_instance(s, tx));
        }),
    ))
}
