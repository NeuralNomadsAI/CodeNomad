use crate::{State, strings, workspace};
use rune::El;

pub(crate) fn strip(s: &State, touch: bool, skip_tab: bool) -> El {
    let Some(projection) = workspace::tab_strip_projection(s) else {
        return rune::el();
    };
    let tabs: Vec<_> = projection
        .tabs
        .iter()
        .map(|tab| rune_theme_codenomad::tabs::ProjectTab {
            id: tab.id.as_str(),
            title: tab.title.as_str(),
            help: tab.help.as_deref(),
            kind: tab.kind,
            status: tab.status,
            // `close` ignores presses while busy; hiding the button for that instant
            // would flicker the whole strip on every session switch.
            closable: tab.closable,
        })
        .collect();
    let actions: Vec<El> = if super::tab_strip_menu::is_collapsed(s) {
        vec![super::tab_strip_menu::trigger(s, touch, skip_tab)]
    } else {
        crate::settings::entries(s, touch, skip_tab)
            .into_iter()
            .chain(std::iter::once(super::notifications::history_entry(
                s, touch, skip_tab,
            )))
            .chain(std::iter::once(super::direct::entry(s, touch, skip_tab)))
            .chain(super::remote_control_entry(s, touch, skip_tab))
            .collect()
    };
    let search_visible = crate::timeline::search::available(s);
    let close_shadowed: &[&str] = if !super::launcher_replaces_project(s)
        && s.screen.launcher().is_some_and(|l| l.project.is_some())
    {
        if search_visible {
            &["session-search", "session-new", "new-instance"]
        } else {
            &["session-new", "new-instance"]
        }
    } else {
        &["new-instance"]
    };
    let new_help = crate::settings::with_shortcut_label_excluding(
        s,
        strings::t("instanceTabs.new.launcherTitle"),
        "new-instance",
        &close_shadowed[..close_shadowed.len() - 1],
    );
    let active_close_help = crate::settings::with_shortcut_label_excluding(
        s,
        strings::t("instanceTab.actions.close.ariaLabel"),
        "close-instance",
        close_shadowed,
    );
    let menu_look = rune_theme_codenomad::layout::popup_menu_look();
    let project_ids: Vec<_> = projection
        .tabs
        .iter()
        .filter(|tab| tab.is_workspace)
        .map(|tab| tab.id.as_str())
        .collect();
    let finger = touch || s.shell.touch();
    let interaction = rune_theme_codenomad::tabs::StripInteraction {
        state: &s.shell.tab_strip,
        state_mut: |s: &mut State| &mut s.shell.tab_strip,
        can_reorder: !workspace::busy(s) && projection.tabs.len() > 1,
        finger,
        can_select: |s: &State| !workspace::busy(s),
        on_move: std::rc::Rc::new(|s: &mut State, tab_id, target_id, after, tx| {
            workspace::move_tab(s, tab_id, target_id, after, tx);
        }),
        on_tab_context: Some((
            &project_ids,
            std::rc::Rc::new(move |s, id, point, tx| {
                strings::with_locale(crate::settings::app_locale(s), || {
                    tab_context(s, id, point, menu_look.clone(), tx);
                });
            }),
        )),
        on_new_context: Some(super::new_instance_launcher::open_from_strip),
    };
    rune_theme_codenomad::tabs::strip_interactive(
        touch,
        strings::locale(),
        &tabs,
        projection.active_id.as_deref(),
        &new_help,
        &active_close_help,
        skip_tab,
        interaction,
        move |s, id, tx| {
            let pointer_switch = !finger
                && !tx.by_keys()
                && s.workspace.as_ref().is_some_and(|ui| ui.active_key() != id);
            workspace::select(s, id, tx);
            if pointer_switch && workspace::active_workspace(s).is_some_and(|(key, _)| key == id) {
                focus_project(s, tx);
            }
        },
        workspace::close,
        workspace::new_tab,
        actions,
    )
}

fn focus_project(s: &State, tx: &mut rune::Tx) {
    if super::shortcut_blocked_for_menu(s) || s.shell.has_floating() {
        return;
    }
    if workspace::active_session(s).is_some() {
        if crate::timeline::conversation_shown(s) || s.screen.is_launcher() {
            // Cold restores can mount the conversation on a later frame.
            // Rune cancels this request on the next key or pointer press.
            tx.focus_when_shown("history", false);
        }
    } else if s.shell.visible(0) {
        tx.focus_when_shown("session-list", false);
    } else if s.no_session_composer_active() {
        tx.focus("composer", false);
    }
}

fn tab_context(
    s: &mut State,
    id: &str,
    point: (f32, f32),
    look: rune_theme_codenomad::layout::PopupMenuLook,
    tx: &mut rune::Tx,
) {
    let Some(temporary) = workspace::tab_is_temporary_workspace(s, id) else {
        return;
    };
    if super::shortcut_blocked_for_menu(s) {
        return;
    }
    let rename = strings::t("instanceTab.actions.rename");
    let keep = temporary.then(|| {
        (
            strings::t("instanceTab.actions.keepTemporary"),
            super::temporary::can_keep_tab(s, id),
        )
    });
    let scope = s.input_scope.clone();
    let id = id.to_owned();
    let return_focus = format!("t-{id}");
    rune_theme_codenomad::tabs::project_tab_menu(
        tx,
        point,
        look,
        rename,
        keep,
        move |s: &mut State, picked, tx| {
            if !s.current_scope(&scope) || super::shortcut_blocked_for_menu(s) {
                return;
            }
            strings::with_locale(crate::settings::app_locale(s), || match picked {
                Some("rename") => {
                    super::tab_rename::open_for_tab_with_return_focus(
                        s,
                        &id,
                        Some(return_focus.clone()),
                        tx,
                    );
                }
                Some("keep") => {
                    super::temporary::keep_tab(s, &id, tx);
                }
                _ => {}
            });
        },
    );
}
