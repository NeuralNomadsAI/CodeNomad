use super::{
    DIALOG_KEY, LIST_KEY, NEW_TAB_KEY, RecentKind, SCRIM_KEY, SEARCH_FIELD, TEMPORARY_BUTTON,
    blocked_by_higher_modal, dismiss_outside, explicit_selection, filtered_entries, handle_key,
    is_open, item_key, join_open_tab, open_badge_key, open_temporary, resolved_selection,
    select_entry,
};
use crate::{
    State,
    launcher::recent,
    screen,
    shell::temporary,
    strings::{locale, t, with_locale},
};
use rune::{El, Tx};
use rune_theme_codenomad::{
    launcher as launcher_theme, layout, shell::new_instance_launcher as popover_theme,
};

pub(super) use rune_theme_codenomad::search_field::{QUERY_AUTOFILL, QUERY_INPUT_MODE};

pub(crate) fn append_overlay(s: &State, layer: &mut Vec<El>) {
    if !is_open(s) || blocked_by_higher_modal(s) {
        return;
    }
    let menu = &s.shell.new_instance_launcher;
    let scope = menu.scope.clone().unwrap_or_else(|| s.input_scope.clone());
    let render_locale = locale();
    let title = t("newInstanceLauncher.recentTitle");
    let description = t("newInstanceLauncher.description");
    let (entries, has_any) = filtered_entries(s);
    let highlighted = explicit_selection(&entries, menu.selected_key.as_deref());
    let active_descendant =
        resolved_selection(&entries, menu.selected_key.as_deref()).map(item_key);
    let search_field =
        layout::hinted_field(&menu.query, t("newInstanceLauncher.searchPlaceholder"))
            .label(t("newInstanceLauncher.searchLabel"))
            .input_mode(QUERY_INPUT_MODE)
            .autofill(QUERY_AUTOFILL)
            .active_descendant(active_descendant)
            .on_edit({
                let scope = scope.clone();
                move |s: &mut State| {
                    if s.current_scope(&scope) {
                        &mut s.shell.new_instance_launcher.query
                    } else {
                        &mut s.rejected_edit
                    }
                }
            })
            .on_change(screen::action_tx(&scope, |s, tx| {
                s.shell.new_instance_launcher.selected_key = None;
                s.shell.new_instance_launcher.ignore_pointer_hover = true;
                tx.scroll_to_instant(LIST_KEY, 0.0, 0.0);
            }))
            .on_key({
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            });
    let clear_label = (!menu.query.text.is_empty()).then(|| t("sessionList.status.clear"));

    let now_ms = recent::now_epoch_ms();
    // Folder rows are on the server of the tab on screen.
    let source = s
        .screen
        .launcher()
        .and_then(|l| l.saved_server.as_ref())
        .map(|selected| {
            codenomad_client::settings::servers::display_name(
                &selected.profile,
                &crate::settings::remote_servers_snapshot(s),
            )
        })
        .unwrap_or_else(|| t("folderSelection.browseMenu.thisComputer").to_owned());
    let source_prefix = format!("{source} ·");
    let sidecar_subtitle = t("folderSelection.recent.sidecar");
    let open_elsewhere_label = t("folderSelection.recent.openElsewhere");

    let mut rows = Vec::new();
    if entries.is_empty() {
        let message = if has_any {
            t("newInstanceLauncher.noMatch")
        } else {
            t("newInstanceLauncher.empty")
        };
        rows.push(
            rune_theme_codenomad::feedback::EmptyState::row(message)
                .text_role(rune_theme_codenomad::TextRole::Body)
                .build(),
        );
    } else {
        for (index, entry) in entries.iter().enumerate() {
            let (glyph, prefix, subtitle, literal_subtitle, a11y_label) = match entry.kind {
                RecentKind::Device(ref target) => (
                    if target.sidecar {
                        &launcher_theme::SIDECAR
                    } else if target.profile.is_empty() {
                        &launcher_theme::FOLDER
                    } else {
                        &launcher_theme::SERVER
                    },
                    None,
                    entry.display_path.as_str(),
                    !target.sidecar,
                    format!("{} · {}", entry.label, entry.display_path),
                ),
                RecentKind::Local => (
                    &launcher_theme::FOLDER,
                    Some(source_prefix.as_str()),
                    entry.display_path.as_str(),
                    true,
                    format!("{} · {source} · {}", entry.label, entry.path),
                ),
                RecentKind::SideCar => (
                    &launcher_theme::SIDECAR,
                    None,
                    sidecar_subtitle,
                    false,
                    entry.label.clone(),
                ),
            };
            let rel = entry
                .last_accessed
                .map(|ts| recent::format_relative_time(ts, now_ms));
            let open_badge = entry.open_tab_index.map(|tab_index| {
                let badge_a11y = format!(
                    "{} · {}",
                    t("folderSelection.recent.switchToOpenProject"),
                    a11y_label
                );
                let badge_scope = scope.clone();
                launcher_theme::open_badge_button(
                    &open_badge_key(index),
                    t("folderSelection.recent.openBadge"),
                    &badge_a11y,
                    t("folderSelection.recent.switchToOpenProject"),
                    false,
                    move |s: &mut State, tx: &mut Tx| {
                        if s.current_scope(&badge_scope) {
                            with_locale(render_locale, || join_open_tab(s, tab_index, tx));
                        }
                    },
                )
            });
            let open_elsewhere = entry.open_elsewhere.then_some(open_elsewhere_label);
            let entry_key = entry.key.clone();
            let hover_key = entry_key.clone();
            let move_key = entry_key.clone();
            let hover_scope = scope.clone();
            let move_scope = scope.clone();
            let select_scope = scope.clone();
            let row_key = item_key(index);
            rows.push(launcher_theme::recent_option_row(
                launcher_theme::RecentRow {
                    key: &row_key,
                    glyph,
                    display_name: &entry.label,
                    source_prefix: prefix,
                    display_path: subtitle,
                    literal_subtitle,
                    relative_time: rel.as_deref(),
                    open_badge,
                    open_elsewhere,
                    a11y_label: &a11y_label,
                    disabled: false,
                },
                highlighted == Some(index),
                move |s: &mut State, hovered, _| {
                    if !s.current_scope(&hover_scope) {
                        return;
                    }
                    let menu = &mut s.shell.new_instance_launcher;
                    if menu.ignore_pointer_hover {
                        return;
                    }
                    if hovered {
                        menu.selected_key = Some(hover_key.clone());
                    } else if menu.selected_key.as_ref() == Some(&hover_key) {
                        menu.selected_key = None;
                        menu.last_pointer_pos = None;
                    }
                },
                move |s: &mut State, pos| {
                    if !s.current_scope(&move_scope) {
                        return;
                    }
                    if s.shell.new_instance_launcher.last_pointer_pos != Some(pos) {
                        s.shell.new_instance_launcher.last_pointer_pos = Some(pos);
                        s.shell.new_instance_launcher.ignore_pointer_hover = false;
                        s.shell.new_instance_launcher.selected_key = Some(move_key.clone());
                    }
                },
                move |s: &mut State, tx: &mut Tx| {
                    if s.current_scope(&select_scope) {
                        with_locale(render_locale, || select_entry(s, &entry_key, tx));
                    }
                },
            ));
        }
    }

    let header_action = temporary::can_create(s).then(|| {
        popover_theme::temporary_button(
            TEMPORARY_BUTTON,
            t("folderSelection.temporary.button"),
            false,
            screen::action_tx(&scope, open_temporary),
        )
    });

    let key_scope = scope.clone();
    let dismiss_scope = scope.clone();
    popover_theme::popover(
        DIALOG_KEY,
        SCRIM_KEY,
        NEW_TAB_KEY,
        title,
        description,
        menu.viewport,
        header_action,
        search_field,
        SEARCH_FIELD,
        clear_label,
        screen::action_tx(&scope, |s, tx| {
            s.shell.new_instance_launcher.query = rune::TextEdit::new("");
            s.shell.new_instance_launcher.selected_key = None;
            s.shell.new_instance_launcher.ignore_pointer_hover = true;
            tx.scroll_to_instant(LIST_KEY, 0.0, 0.0);
            tx.focus(SEARCH_FIELD, tx.focus_visible());
        }),
        LIST_KEY,
        rows,
        move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && with_locale(render_locale, || handle_key(s, event, tx))
        },
        move |s: &mut State, tx: &mut Tx| {
            if s.current_scope(&dismiss_scope) {
                with_locale(render_locale, || dismiss_outside(s, tx));
            }
        },
        layer,
    );
}
