use super::source_action;
use crate::{
    State,
    launcher::{self, recent},
    shell::tab_rename,
    strings::t,
    workspace,
};
use rune::El;
use rune_theme_codenomad::{
    action_menu::{self, MenuTrigger},
    launcher as theme,
    shell::icons,
};
use std::rc::Rc;

pub(super) fn build_recent_menu(
    s: &State,
    entry: &recent::RecentEntry,
    disabled: bool,
) -> (El, Option<El>) {
    let Some(l) = s.screen.launcher() else {
        return (rune::el(), None);
    };
    let scope = s.input_scope.clone();
    let key = entry.menu_key();
    let label = format!(
        "{} · {}",
        t("folderSelection.recent.actions"),
        entry.display_name
    );
    let trigger_key = format!("{key}:trigger");

    let items = match &entry.kind {
        recent::RecentKind::Device(target) => {
            if l.device_tabs.selected.is_some() {
                return (rune::el(), None);
            }
            let id = target.key.clone();
            let mut item = action_menu::Item::new(
                "remove",
                t("folderSelection.recent.remove"),
                source_action(&scope, l, move |s, tx| {
                    launcher::device_tabs::remove(s, &id, tx)
                }),
            );
            item.icon = Some(Rc::new(|| action_menu::item_icon(&theme::TRASH)));
            item.disabled = disabled;
            let mut items = Vec::new();
            if !target.sidecar {
                let id = target.key.clone();
                let tab = entry.open_tab_key.clone();
                let seed = entry.display_name.clone();
                let mut rename = action_menu::Item::new(
                    "rename",
                    t("folderSelection.recent.rename"),
                    source_action(&scope, l, move |s, tx| {
                        tab_rename::open_for_device(
                            s,
                            &id,
                            tab.clone(),
                            &seed,
                            trigger_key.clone(),
                            tx,
                        );
                    }),
                );
                rename.icon = Some(Rc::new(|| action_menu::item_icon(&icons::PENCIL)));
                rename.disabled = disabled;
                items.push(Rc::new(rename));
            }
            items.push(Rc::new(item));
            items
        }
        recent::RecentKind::Folder => {
            let rename_path = entry.path.clone();
            let rename_seed = entry.display_name.clone();
            let rename_return = trigger_key;
            let mut rename_item = action_menu::Item::new(
                "rename",
                t("folderSelection.recent.rename"),
                source_action(&scope, l, move |s, tx| {
                    tab_rename::open_for_folder(
                        s,
                        &rename_path,
                        &rename_seed,
                        Some(rename_return.clone()),
                        tx,
                    );
                }),
            );
            rename_item.icon = Some(Rc::new(|| action_menu::item_icon(&icons::PENCIL)));
            rename_item.disabled = disabled;

            let remove_path = entry.path.clone();
            let mut remove_item = action_menu::Item::new(
                "remove",
                t("folderSelection.recent.remove"),
                source_action(&scope, l, move |s, tx| {
                    launcher::remove_recent(s, &remove_path, tx);
                }),
            );
            remove_item.icon = Some(Rc::new(|| action_menu::item_icon(&theme::TRASH)));
            remove_item.disabled = disabled;
            vec![Rc::new(rename_item), Rc::new(remove_item)]
        }
        recent::RecentKind::SideCar(sidecar) => {
            let remove_id = sidecar.id.clone();
            let mut remove_item = action_menu::Item::new(
                "remove",
                t("folderSelection.recent.remove"),
                source_action(&scope, l, move |s, tx| {
                    launcher::remove_sidecar_recent(s, &remove_id, tx);
                }),
            );
            remove_item.icon = Some(Rc::new(|| action_menu::item_icon(&theme::TRASH)));
            remove_item.disabled = disabled;
            vec![Rc::new(remove_item)]
        }
    };

    let mut menu = action_menu::Menu::new(&key, &label, items);
    menu.min_width = Some(action_menu::WIDE_MIN_WIDTH);
    menu.single_line_labels = true;
    let open_key = key.clone();
    let open_scope = scope;
    menu.on_open_change = Some(Rc::new(move |s: &mut State, open, _| {
        if s.current_scope(&open_scope)
            && let Some(l) = s.screen.launcher_mut()
        {
            if open {
                l.open_recent_menu = Some(open_key.clone());
            } else if l.open_recent_menu.as_deref() == Some(open_key.as_str()) {
                l.open_recent_menu = None;
            }
        }
    }));
    action_menu::view(
        &l.recent_menu,
        launcher::recent_menu_state,
        Rc::new(menu),
        MenuTrigger::compact(&label),
        theme::menu_viewport_width(s.shell.width()),
    )
}

pub fn overlays(s: &State, layer: &mut Vec<El>) {
    let Some(l) = s.screen.launcher() else {
        return;
    };
    if l.connection.is_none() || l.authentication_required || l.open_recent_menu.is_none() {
        return;
    }
    let waiting = !workspace::input_ready(s);
    let recents = recent::collect_recent_entries(s);
    for entry in &recents {
        let key = entry.menu_key();
        if l.open_recent_menu.as_deref() == Some(key.as_str()) {
            let (_trigger, popover) = build_recent_menu(s, entry, l.pending || waiting);
            layer.extend(popover);
            break;
        }
    }
}
