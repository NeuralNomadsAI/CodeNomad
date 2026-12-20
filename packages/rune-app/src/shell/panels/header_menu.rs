use crate::{State, screen, settings, strings::t};
use rune::El;
use rune_theme_codenomad::{
    action_menu::{self, Item, MenuTrigger, SurfaceOptions},
    shell::{
        icons::{COMMAND, GLOBE, PENCIL, SEARCH},
        transcript_filters::LIST_FILTER,
    },
};
use std::rc::Rc;

pub(crate) const TRIGGER: &str = "session-header-actions-menu";
const POPOVER: &str = "session-header-actions-popover";

const ITEM_COMMAND_PALETTE: &str = "header-menu-command-palette";
const ITEM_HISTORY_SEARCH: &str = "header-menu-history-search";
const ITEM_TRANSCRIPT_FILTERS: &str = "header-menu-transcript-filters";
const ITEM_WEB_PREVIEW: &str = "header-menu-web-preview";
const ITEM_RENAME_TAB: &str = "header-menu-rename-tab";

pub(super) fn close(s: &mut State) {
    s.shell.header_menu_open = false;
}

fn open(s: &mut State) {
    s.shell.header_menu_open = true;
    settings::transcript_filters::close(s);
}

fn last_item_key(s: &State) -> &'static str {
    if crate::shell::tab_rename::can_rename_active(s) {
        ITEM_RENAME_TAB
    } else if settings::transcript_filters::available(s) {
        ITEM_TRANSCRIPT_FILTERS
    } else if crate::preview::active_session_id(s).is_some() {
        ITEM_WEB_PREVIEW
    } else if crate::timeline::search::header_visible(s) {
        ITEM_HISTORY_SEARCH
    } else {
        ITEM_COMMAND_PALETTE
    }
}

pub(super) fn trigger(s: &State, touch: bool) -> El {
    let open_now = s.shell.header_menu_open;
    let label = t("messageItem.actions.more");
    let last = last_item_key(s);
    let change_scope = s.input_scope.clone();
    let focus_scope = s.input_scope.clone();
    action_menu::trigger_view(
        MenuTrigger::toolbar(label, touch),
        open_now,
        TRIGGER,
        POPOVER,
        Some(ITEM_COMMAND_PALETTE.to_owned()),
        Some(last.to_owned()),
        move |s: &mut State, toggle, _| {
            if !s.current_scope(&change_scope) {
                return false;
            }
            if toggle && s.shell.header_menu_open {
                close(s);
                false
            } else {
                open(s);
                true
            }
        },
    )
    .on_focus_change(move |s: &mut State, focused, tx| {
        if focused
            && s.current_scope(&focus_scope)
            && std::mem::take(&mut s.shell.pending_header_palette)
        {
            crate::shell::command_palette::toggle(s, tx);
        }
    })
}

fn active_shortcut(s: &State, action: &str) -> Option<String> {
    let label = settings::shortcut_label(s, action);
    (!label.is_empty()).then_some(label)
}

fn header_item(
    key: &'static str,
    glyph: &'static action_menu::Glyph,
    label: &str,
    active: bool,
    shortcut: Option<String>,
    press: impl Fn(&mut State, &mut rune::Tx) + 'static,
) -> Item<State> {
    let mut item = Item::new(key, label, press);
    item.shortcut = shortcut;
    item.icon = Some(Rc::new(move || {
        action_menu::item_icon_active(glyph, active)
    }));
    item.selected = active;
    item
}

pub(super) fn overlay(s: &State, bounds: &str, available_width: f32, overlays: &mut Vec<El>) {
    if !s.shell.header_menu_open {
        return;
    }
    let available_width =
        (available_width.is_finite() && available_width > 0.0).then_some(available_width);
    let scope = s.input_scope.clone();
    let mut items = Vec::with_capacity(5);

    items.push(header_item(
        ITEM_COMMAND_PALETTE,
        &COMMAND,
        t("commandPalette.title"),
        crate::shell::command_palette::is_open(s),
        active_shortcut(s, "open-command-palette"),
        screen::action_tx(&scope, |s, tx| {
            close(s);
            if tx.focused() == Some(TRIGGER) {
                crate::shell::command_palette::toggle(s, tx);
            } else {
                s.shell.pending_header_palette = true;
                tx.focus(TRIGGER, tx.focus_visible() || tx.by_keys());
            }
        }),
    ));

    if crate::timeline::search::header_visible(s) {
        items.push(header_item(
            ITEM_HISTORY_SEARCH,
            &SEARCH,
            t("messageSection.search.ariaLabel"),
            crate::timeline::search::is_open(s),
            crate::timeline::search::available(s)
                .then(|| active_shortcut(s, "session-search"))
                .flatten(),
            screen::action_tx(&scope, |s, tx| {
                let was_open = crate::timeline::search::is_open(s);
                close(s);
                crate::timeline::search::toggle(s, tx);
                if was_open {
                    tx.focus(TRIGGER, tx.focus_visible() || tx.by_keys());
                }
            }),
        ));
    }

    if crate::preview::active_session_id(s).is_some() {
        let active = crate::preview::is_showing_for_active_session(s);
        items.push(header_item(
            ITEM_WEB_PREVIEW,
            &GLOBE,
            t(if active {
                "sessionPreview.chat.button"
            } else {
                "sessionPreview.open.button"
            }),
            active,
            None,
            screen::action_tx(&scope, |s, tx| {
                close(s);
                crate::preview::toggle_active_session(s, tx);
            }),
        ));
    }

    if settings::transcript_filters::available(s) {
        items.push(header_item(
            ITEM_TRANSCRIPT_FILTERS,
            &LIST_FILTER,
            t("transcriptFilters.title"),
            settings::transcript_filters::is_open(s),
            None,
            screen::action_tx(&scope, |s, tx| {
                close(s);
                settings::transcript_filters::open(s);
                if tx.by_keys() || tx.press_point().is_none() {
                    tx.focus_when_shown(
                        settings::transcript_filters::initial_focus_target(s),
                        true,
                    );
                }
            }),
        ));
    }

    if crate::shell::tab_rename::can_rename_active(s) {
        items.push(header_item(
            ITEM_RENAME_TAB,
            &PENCIL,
            t("instanceTab.actions.rename"),
            crate::shell::tab_rename::is_open(s),
            None,
            screen::action_tx(&scope, |s, tx| {
                close(s);
                crate::shell::tab_rename::open_active_with_return_focus(
                    s,
                    Some(TRIGGER.to_owned()),
                    tx,
                );
            }),
        ));
    }

    overlays.push(action_menu::surface(
        POPOVER.into(),
        t("messageItem.actions.more"),
        TRIGGER,
        SurfaceOptions {
            bounds: Some(bounds),
            min_width: Some(action_menu::HEADER_MIN_WIDTH),
            ..Default::default()
        },
        action_menu::controlled_rows_in(items, true, available_width),
        screen::action_tx(&scope, |s, _| close(s)),
    ));
}
