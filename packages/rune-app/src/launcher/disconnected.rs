//! Instance disconnected modal (`packages/ui/src/components/instance-disconnected-modal.tsx`).
use crate::{
    State, screen,
    strings::{locale, t, with_locale},
    workspace,
};
use rune::{El, Key, KeyEvent, Mods, Tx};
use rune_theme_codenomad::{catalogue, launcher::dialogs};

#[derive(Clone)]
struct DisconnectedInstance {
    workspace_id: String,
    tab_key: Option<String>,
    folder: Option<String>,
    reason: Option<String>,
    connection_generation: u64,
}

#[derive(Default)]
pub(crate) struct DisconnectedState {
    active: Option<DisconnectedInstance>,
    /// Deferred close queued only if `close_ordinary` was skipped by a transient busy flag.
    pending_close: Option<(String, u64)>,
}

impl DisconnectedState {
    pub(crate) fn clear(&mut self) {
        self.active = None;
        self.pending_close = None;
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
            .is_some_and(|entry| entry.connection_generation == l.connection_generation)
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
    s.status_permissions.detach_workspace(&workspace_id);
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    let connection_generation = l.connection_generation;
    l.disconnected.active = Some(DisconnectedInstance {
        workspace_id,
        tab_key,
        folder: folder.filter(|f| !f.trim().is_empty()),
        reason: reason.filter(|r| !r.trim().is_empty()),
        connection_generation,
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

fn transient_close_busy(s: &State) -> bool {
    s.status_permissions.settling()
        || s.transcript_display.messages.pending()
        || s.temporary.in_flight()
        || s.screen.launcher().is_some_and(|l| l.pending)
        || !workspace::input_ready(s)
}

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let pending = s
        .screen
        .launcher()
        .and_then(|l| l.disconnected.pending_close.clone());
    let Some((tab_key, connection_generation)) = pending else {
        return false;
    };
    let same_connection = s
        .screen
        .launcher()
        .is_some_and(|l| l.connection_generation == connection_generation);
    if !same_connection {
        if let Some(l) = s.screen.launcher_mut() {
            l.disconnected.pending_close = None;
        }
        return false;
    }
    if transient_close_busy(s) {
        return false;
    }
    if let Some(l) = s.screen.launcher_mut() {
        l.disconnected.pending_close = None;
    }
    if !s.documents.has_tab_edits(&tab_key) {
        workspace::close_ordinary(s, &tab_key, tx);
        tx.instant();
        return true;
    }
    false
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
        workspace::open_tab_for_workspace(s, &entry.workspace_id).or_else(|| {
            entry
                .folder
                .as_deref()
                .and_then(|folder| workspace::open_tab_for_folder(s, folder))
        })
    });
    if let Some(tab_key) = target_tab {
        let had_tab = workspace::has_tab_key(s, &tab_key);
        workspace::close_ordinary(s, &tab_key, tx);
        let still_open = workspace::has_tab_key(s, &tab_key);
        // Never keep an undismissable modal up when close_ordinary is blocked (e.g. unsaved
        // editor edits or drafts): always restore window control, and queue a one-shot retry
        // only when a transient busy flag deferred the close.
        if had_tab
            && still_open
            && !s.documents.has_tab_edits(&tab_key)
            && transient_close_busy(s)
            && let Some(l) = s.screen.launcher_mut()
        {
            l.disconnected.pending_close = Some((tab_key, entry.connection_generation));
        }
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
    let scope = s.input_scope.clone();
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

#[cfg(all(test, not(target_arch = "wasm32")))]
mod duplicate_tab_tests {
    use super::*;
    use crate::catalog::Project;

    #[test]
    fn close_instance_closes_only_the_disconnected_duplicate_sibling_tab() {
        let mut rt = rune::Runtime::new(
            crate::init(),
            |_, _| rune::el(),
            (800.0, 600.0),
            rune::Env::new(true, 1.0),
        );
        rt.update(|s, tx| {
            crate::gallery::shell::fixture(s);
            let mut ui = workspace::Ui::new();
            ui.fixture_ready();
            s.workspace = Some(ui);
            let p_a = Project {
                id: "ws-dup-a".into(),
                path: "/repo/dup".into(),
                temporary: false,
            };
            let p_b = Project {
                id: "ws-dup-b".into(),
                path: "/repo/dup".into(),
                temporary: false,
            };
            if let Some(l) = s.screen.launcher_mut() {
                l.project = Some(p_a.clone());
            }
            workspace::opened(s, &p_a);
            workspace::new_tab(s, tx);
            if let Some(l) = s.screen.launcher_mut() {
                l.project = Some(p_b.clone());
            }
            workspace::opened(s, &p_b);
            assert_eq!(s.workspace.as_ref().unwrap().tab_count(), 2);
            let tab_b = workspace::open_tab_for_workspace(s, "ws-dup-b");
            assert_eq!(tab_b.as_deref(), Some("tab-1"));
            assert_eq!(
                workspace::open_tab_for_workspace(s, "ws-dup-a").as_deref(),
                Some("tab-0")
            );
            show(
                s,
                "ws-dup-b".into(),
                tab_b,
                Some("/repo/dup".into()),
                None,
                tx,
            );
            close_instance(s, tx);
        });
        assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 1);
        assert!(
            workspace::has_tab_key(&rt.state, "tab-0"),
            "healthy sibling tab-0 must stay open"
        );
        assert!(
            !workspace::has_tab_key(&rt.state, "tab-1"),
            "disconnected tab-1 must be closed"
        );
        assert!(
            rt.state
                .screen
                .launcher()
                .is_some_and(|l| l.disconnected.pending_close.is_none()),
            "surviving sibling tab must not trigger a spurious pending_close retry"
        );
    }

    #[test]
    fn close_instance_without_tab_key_resolves_duplicate_by_workspace_id() {
        let mut rt = rune::Runtime::new(
            crate::init(),
            |_, _| rune::el(),
            (800.0, 600.0),
            rune::Env::new(true, 1.0),
        );
        rt.update(|s, tx| {
            crate::gallery::shell::fixture(s);
            let mut ui = workspace::Ui::new();
            ui.fixture_ready();
            s.workspace = Some(ui);
            let p_a = Project {
                id: "ws-dup-a".into(),
                path: "/repo/dup".into(),
                temporary: false,
            };
            let p_b = Project {
                id: "ws-dup-b".into(),
                path: "/repo/dup".into(),
                temporary: false,
            };
            if let Some(l) = s.screen.launcher_mut() {
                l.project = Some(p_a.clone());
            }
            workspace::opened(s, &p_a);
            workspace::new_tab(s, tx);
            if let Some(l) = s.screen.launcher_mut() {
                l.project = Some(p_b.clone());
            }
            workspace::opened(s, &p_b);
            assert_eq!(s.workspace.as_ref().unwrap().tab_count(), 2);
            show(
                s,
                "ws-dup-b".into(),
                None,
                Some("/repo/dup".into()),
                None,
                tx,
            );
            close_instance(s, tx);
        });
        assert_eq!(rt.state.workspace.as_ref().unwrap().tab_count(), 1);
        assert!(
            workspace::has_tab_key(&rt.state, "tab-0"),
            "healthy sibling tab-0 must stay open when resolving by workspace_id"
        );
        assert!(
            !workspace::has_tab_key(&rt.state, "tab-1"),
            "disconnected tab-1 must be closed when resolving by workspace_id"
        );
        assert!(
            rt.state
                .screen
                .launcher()
                .is_some_and(|l| l.disconnected.pending_close.is_none()),
            "surviving sibling tab must not trigger a spurious pending_close retry"
        );
    }
}
