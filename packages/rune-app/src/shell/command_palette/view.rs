use super::{
    CLOSE_KEY, FIELD, actions, blocked_by_higher_modal, close, execute_by_entry, handle_key,
    on_query_edited, palette_open, prune_confirm_open,
    targets::{Group, Selection, default_selection, resolve_selection, visible_entries},
    toggle,
};
use crate::{
    State, screen, settings,
    strings::{locale, t, with_locale},
};
use rune::El;
use rune_theme_codenomad::{catalogue, layout, shell::command_palette as theme};

pub(super) use rune_theme_codenomad::search_field::{QUERY_AUTOFILL, QUERY_INPUT_MODE};

pub(crate) fn trigger(s: &State, touch: bool) -> El {
    let label = t("instanceShell.commandPalette.openAriaLabel");
    let help = settings::with_shortcut_label(s, label, "open-command-palette");
    theme::trigger(
        label,
        help,
        palette_open(s),
        touch,
        screen::action_tx(&s.input_scope, toggle),
    )
}

pub(crate) fn overlay(s: &State) -> Option<El> {
    if blocked_by_higher_modal(s) {
        return None;
    }
    if let Some(dialog) = s.command_palette.export.as_deref() {
        return Some(dialog.view(s));
    }
    if prune_confirm_open(s) {
        return actions::prune_confirm_overlay(s);
    }
    if !palette_open(s) {
        return actions::prune_scanning(s)
            .then(|| theme::prune_scan_status(t("toolCall.renderer.action.planning")));
    }
    let palette = &s.command_palette;
    let scope = palette
        .scope
        .clone()
        .unwrap_or_else(|| s.input_scope.clone());
    let render_locale = locale();
    let title = t("commandPalette.title");
    let items = visible_entries(s);
    let selected = resolve_selection(&items, &palette.selected);
    let active_descendant = selected.map(|index| items[index].row_key());
    let search_field = layout::hinted_field(&palette.query, t("commandPalette.searchPlaceholder"))
        .label(t("commandPalette.searchPlaceholder"))
        .input_mode(QUERY_INPUT_MODE)
        .autofill(QUERY_AUTOFILL)
        .active_descendant(active_descendant)
        .on_edit({
            let scope = scope.clone();
            move |s: &mut State| {
                if s.current_scope(&scope) {
                    &mut s.command_palette.query
                } else {
                    &mut s.rejected_edit
                }
            }
        })
        .on_change(screen::action_tx(&scope, move |s, tx| {
            on_query_edited(s, render_locale, tx);
        }))
        .on_key({
            let scope = scope.clone();
            move |s: &mut State, event, tx| {
                s.current_scope(&scope) && with_locale(render_locale, || handle_key(s, event, tx))
            }
        });
    let clear_label = (!palette.query.text.is_empty()).then(|| t("sessionList.status.clear"));
    use rune_theme_codenomad::window_control::{CloseKind, close_button};
    let close_control = close_button(
        CloseKind::Window,
        t("toastHistory.close"),
        screen::action_tx(&scope, close),
    )
    .key(CLOSE_KEY);
    let mut rows = Vec::new();
    if items.is_empty() {
        let query = palette.query.text.trim();
        let message = catalogue::format(render_locale, "commandPalette.empty", &[("query", query)]);
        rows.push(
            rune_theme_codenomad::feedback::EmptyState::row(&message)
                .centered()
                .build(),
        );
    } else {
        let shortcut_budget = theme::shortcut_width_budget(palette.viewport.0);
        let mut active_group: Option<Group> = None;
        for (index, item) in items.iter().enumerate() {
            if active_group != Some(item.group) {
                active_group = Some(item.group);
                rows.push(theme::category_heading(item.group.label()));
            }
            let row_key = item.row_key();
            let hover_id = item.id.clone();
            let press_id = item.id.clone();
            let shortcut = item.shortcut(s);
            let hover_scope = scope.clone();
            let press_scope = scope.clone();
            let mut row_el = theme::command_row(
                row_key,
                item.label.as_ref(),
                item.description.as_deref(),
                shortcut.as_deref(),
                shortcut_budget,
                selected == Some(index),
                item.disabled,
                move |s: &mut State, hovered, _| {
                    if hovered
                        && s.current_scope(&hover_scope)
                        && !s.command_palette.ignore_pointer_hover
                    {
                        s.command_palette.selected = Selection::Pinned(hover_id.clone());
                    }
                },
                move |s: &mut State, tx| {
                    if s.current_scope(&press_scope) {
                        with_locale(render_locale, || {
                            execute_by_entry(s, &press_id, tx);
                        });
                    }
                },
            );
            if !item.disabled {
                let move_scope = scope.clone();
                let move_id = item.id.clone();
                row_el = row_el.on_pointer_move(move |s: &mut State, p| {
                    if !s.current_scope(&move_scope) {
                        return;
                    }
                    let pos = (p.x, p.y);
                    if s.command_palette.last_pointer_pos != Some(pos) {
                        s.command_palette.last_pointer_pos = Some(pos);
                        s.command_palette.ignore_pointer_hover = false;
                        s.command_palette.selected = Selection::Pinned(move_id.clone());
                    }
                });
            }
            rows.push(row_el);
        }
    }
    let mut list = theme::list(title, palette.viewport.1, rows);
    let reveal_gen = palette.query_generation;
    if selected.is_none()
        && palette.selected == Selection::InitialEmpty(reveal_gen)
        && !items.is_empty()
        && items.iter().all(|item| item.group == Group::Files)
    {
        let reveal_scope = scope.clone();
        list = list.on_layout_tx(move |s: &mut State, _, tx| {
            if s.current_scope(&reveal_scope)
                && palette_open(s)
                && !blocked_by_higher_modal(s)
                && s.command_palette.query_generation == reveal_gen
                && s.command_palette.selected == Selection::InitialEmpty(reveal_gen)
            {
                let current_items = with_locale(render_locale, || visible_entries(s));
                if !current_items.is_empty()
                    && current_items.iter().all(|item| item.group == Group::Files)
                    && let Some(first) = default_selection(&current_items)
                {
                    s.command_palette.selected = Selection::Pinned(current_items[first].id.clone());
                    tx.instant();
                }
            }
        });
    }
    let key_scope = scope.clone();
    let drag_scope = scope.clone();
    Some(theme::modal(
        title,
        search_field,
        FIELD,
        clear_label,
        screen::action_tx(&scope, move |s, tx| {
            s.command_palette.query = rune::TextEdit::new("");
            on_query_edited(s, render_locale, tx);
            tx.focus(FIELD, tx.focus_visible());
        }),
        close_control,
        list,
        palette.viewport,
        &palette.floating,
        move |s: &mut State, gesture, tx| {
            if s.current_scope(&drag_scope) {
                s.command_palette.floating.drag(gesture, tx);
            }
        },
        super::return_focus_target(s),
        move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && with_locale(render_locale, || handle_key(s, event, tx))
        },
        screen::action_tx(&scope, close),
    ))
}
