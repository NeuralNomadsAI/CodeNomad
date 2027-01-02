use crate::{
    State, launcher, screen,
    shell::{
        notifications::{self, Category},
        session_actions,
    },
    strings::t,
};
use rune::Tx;
use rune_theme_codenomad::{
    action_menu::{self, Item, Menu},
    shell::{
        icons::{ARCHIVE, ARCHIVE_RESTORE, COPY, PENCIL, ROTATE_CW, TRASH},
        notices::sidebar as theme,
    },
};
use std::rc::Rc;

pub(super) fn session_menu_state(s: &mut State) -> Option<&mut action_menu::State<State>> {
    s.screen.launcher_mut().map(|l| &mut l.session_menu)
}

fn session_menu_key(id: &str) -> String {
    format!("session-actions-{id}")
}

pub(super) fn copy_session_id(s: &mut State, id: &str, tx: &mut Tx) {
    tx.copy(id.to_owned());
    notifications::emit(s, Category::Copy, None, t("sessionList.copyId.success"));
}

pub(super) struct RowLabels {
    pub(super) untitled: &'static str,
    pub(super) more: &'static str,
    pub(super) favorite_add: &'static str,
    pub(super) favorite_remove: &'static str,
    pub(super) rename: &'static str,
    pub(super) copy: &'static str,
    pub(super) reload: &'static str,
    pub(super) archive: &'static str,
    pub(super) restore: &'static str,
    pub(super) delete: &'static str,
    pub(super) status_needs_permission: &'static str,
    pub(super) status_needs_input: &'static str,
    pub(super) status_retrying: &'static str,
    pub(super) status_reconnecting: &'static str,
    pub(super) status_working: &'static str,
    pub(super) status_compacting: &'static str,
    pub(super) status_idle: &'static str,
    pub(super) status_interrupted: &'static str,
    pub(super) status_clear: &'static str,
    pub(super) mark_tree_read: &'static str,
    pub(super) status_archived: &'static str,
    pub(super) select_checkbox: &'static str,
}

impl RowLabels {
    pub(super) fn resolve() -> Self {
        Self {
            untitled: t("sessionList.session.untitled"),
            more: t("messageItem.actions.more"),
            favorite_add: t("sessionList.favorite.add"),
            favorite_remove: t("sessionList.favorite.remove"),
            rename: t("sessionList.actions.rename.title"),
            copy: t("sessionList.actions.copyId.title"),
            reload: t("sessionList.actions.reload.title"),
            archive: t("sessionList.actions.archive.title"),
            restore: t("sessionList.actions.restore.title"),
            delete: t("sessionList.actions.delete.title"),
            status_needs_permission: t("sessionList.status.needsPermission"),
            status_needs_input: t("sessionList.status.needsInput"),
            status_retrying: t("sessionList.status.retrying"),
            status_reconnecting: t("rune.reconnecting"),
            status_working: t("sessionList.status.working"),
            status_compacting: t("sessionList.status.compacting"),
            status_idle: t("sessionList.status.idle"),
            status_interrupted: t("sessionList.status.interrupted"),
            status_clear: t("sessionList.status.clear"),
            mark_tree_read: t("sessionList.expand.markRead"),
            status_archived: t("sessionList.status.archived"),
            select_checkbox: t("sessionList.selection.checkboxAriaLabel"),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_session_menu(
    scope: &Rc<()>,
    session_id: &str,
    session_title: &str,
    display_label: &str,
    favorite: bool,
    favorite_disabled: bool,
    rename_disabled: bool,
    reload_disabled: bool,
    archived: bool,
    archive_disabled: bool,
    delete_disabled: bool,
    touch: bool,
    row_compact_desktop: bool,
    labels: &RowLabels,
) -> Rc<Menu<State>> {
    let trigger_key = format!("{}:trigger", session_menu_key(session_id));

    let fav_id = session_id.to_owned();
    let mut fav_item = Item::new(
        "favorite",
        if favorite {
            labels.favorite_remove
        } else {
            labels.favorite_add
        },
        screen::action_tx(scope, move |s, tx| {
            session_actions::toggle_favorite(s, fav_id.clone(), tx)
        }),
    );
    fav_item.icon = Some(Rc::new(move || theme::menu_favorite(favorite)));
    fav_item.disabled = favorite_disabled;
    fav_item.select_before_close = true;

    let rename_id = session_id.to_owned();
    let rename_title = session_title.to_owned();
    let rename_return = trigger_key.clone();
    let mut rename_item = Item::new(
        "rename",
        labels.rename,
        screen::action_tx(scope, move |s, tx| {
            session_actions::open_rename(
                s,
                rename_id.clone(),
                rename_title.clone(),
                Some(rename_return.clone()),
                tx,
            )
        }),
    );
    rename_item.icon = Some(Rc::new(|| action_menu::item_icon(&PENCIL)));
    rename_item.disabled = rename_disabled;
    rename_item.select_before_close = false;

    let copy_id = session_id.to_owned();
    let mut copy_item = Item::new(
        "copy-id",
        labels.copy,
        screen::action_tx(scope, move |s, tx| copy_session_id(s, &copy_id, tx)),
    );
    copy_item.icon = Some(Rc::new(|| action_menu::item_icon(&COPY)));
    copy_item.select_before_close = true;

    let reload_id = session_id.to_owned();
    let mut reload_item = Item::new(
        "reload",
        labels.reload,
        screen::action_tx(scope, move |s, tx| {
            launcher::reload_session(s, reload_id.clone(), tx)
        }),
    );
    reload_item.icon = Some(Rc::new(|| action_menu::item_icon(&ROTATE_CW)));
    reload_item.disabled = reload_disabled;
    reload_item.select_before_close = true;

    let arch_id = session_id.to_owned();
    let mut archive_item = Item::new(
        "archive",
        if archived {
            labels.restore
        } else {
            labels.archive
        },
        screen::action_tx(scope, move |s, tx| {
            session_actions::toggle_archive(s, arch_id.clone(), tx)
        }),
    );
    archive_item.icon = Some(Rc::new(move || {
        action_menu::item_icon(if archived { &ARCHIVE_RESTORE } else { &ARCHIVE })
    }));
    archive_item.disabled = archive_disabled;
    archive_item.select_before_close = true;

    let del_id = session_id.to_owned();
    let del_label = display_label.to_owned();
    let del_return = trigger_key;
    let mut delete_item = Item::new(
        "delete",
        labels.delete,
        screen::action_tx(scope, move |s, tx| {
            session_actions::request_delete(
                s,
                del_id.clone(),
                del_label.clone(),
                Some(del_return.clone()),
                tx,
            )
        }),
    );
    delete_item.icon = Some(Rc::new(|| action_menu::item_icon(&TRASH)));
    delete_item.disabled = delete_disabled;
    delete_item.select_before_close = false;

    let mut menu = Menu::new(
        &session_menu_key(session_id),
        labels.more,
        vec![
            Rc::new(fav_item),
            Rc::new(rename_item),
            Rc::new(copy_item),
            Rc::new(reload_item),
            Rc::new(archive_item),
            Rc::new(delete_item),
        ],
    );
    let open_id = session_id.to_owned();
    let change_scope = scope.clone();
    menu.on_open_change = Some(Rc::new(move |s, open, tx| {
        if !s.current_scope(&change_scope) {
            return;
        }
        let mut closed = false;
        if let Some(l) = s.screen.launcher_mut() {
            if open {
                l.open_session_menu = Some((open_id.clone(), touch, row_compact_desktop));
            } else if l
                .open_session_menu
                .as_ref()
                .is_some_and(|(id, _, _)| id == &open_id)
            {
                l.open_session_menu = None;
                closed = true;
            }
        }
        if closed && super::projection::has_deferred_activity_reorder(s) {
            tx.instant();
        }
    }));
    Rc::new(menu)
}
