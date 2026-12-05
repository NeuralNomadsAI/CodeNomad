use crate::{State, screen, settings, strings::t};
use rune::El;
use rune_theme_codenomad::shell::{
    self,
    icons::{COMMAND, GLOBE, PENCIL, SEARCH},
    transcript_filters::LIST_FILTER,
};

pub(crate) const TRIGGER: &str = "session-header-actions-menu";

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
    let focus_scope = s.input_scope.clone();
    shell::header_overflow_trigger(
        label,
        open_now,
        touch,
        ITEM_COMMAND_PALETTE,
        last,
        screen::action_tx(&s.input_scope, |s, _| {
            if s.shell.header_menu_open {
                close(s);
            } else {
                open(s);
            }
        }),
        screen::action_tx(&s.input_scope, |s, _| open(s)),
    )
    .key(TRIGGER)
    .on_focus_change(move |s: &mut State, focused, tx| {
        if focused
            && s.current_scope(&focus_scope)
            && std::mem::take(&mut s.shell.pending_header_palette)
        {
            crate::shell::command_palette::toggle(s, tx);
        }
    })
}

pub(super) fn overlay(s: &State, bounds: &str, overlays: &mut Vec<El>) {
    if !s.shell.header_menu_open {
        return;
    }
    let scope = s.input_scope.clone();
    let mut items = Vec::with_capacity(4);

    items.push(shell::header_overflow_item(
        ITEM_COMMAND_PALETTE,
        &COMMAND,
        t("commandPalette.title"),
        crate::shell::command_palette::is_open(s),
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
        items.push(shell::header_overflow_item(
            ITEM_HISTORY_SEARCH,
            &SEARCH,
            t("messageSection.search.ariaLabel"),
            crate::timeline::search::is_open(s),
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
        items.push(shell::header_overflow_item(
            ITEM_WEB_PREVIEW,
            &GLOBE,
            t(if active {
                "sessionPreview.chat.button"
            } else {
                "sessionPreview.open.button"
            }),
            active,
            screen::action_tx(&scope, |s, tx| {
                close(s);
                crate::preview::toggle_active_session(s, tx);
            }),
        ));
    }

    if settings::transcript_filters::available(s) {
        items.push(shell::header_overflow_item(
            ITEM_TRANSCRIPT_FILTERS,
            &LIST_FILTER,
            t("transcriptFilters.title"),
            settings::transcript_filters::is_open(s),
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
        items.push(shell::header_overflow_item(
            ITEM_RENAME_TAB,
            &PENCIL,
            t("instanceTab.actions.rename"),
            crate::shell::tab_rename::is_open(s),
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

    overlays.push(shell::header_overflow_menu(
        TRIGGER,
        bounds,
        t("messageItem.actions.more"),
        items,
        screen::action_tx(&scope, |s, tx| {
            close(s);
            tx.focus(TRIGGER, true);
        }),
    ));
}
