use crate::{State, screen, strings::t};
use rune::El;
use rune_theme_codenomad::{
    Space, document_reader as theme, feedback, files_panel,
    layout::{self, Layout},
    workspace_tree,
};
use std::borrow::Cow;

/// Standalone Workspace tree wrapped in the shared scrollable Files panel and overlay root.
pub(crate) fn tree(s: &State, width: f32, touch: bool) -> El {
    if s.files.is_none() {
        return rune::el();
    }
    let (surface, overlays) = tree_with_overlays(s, width, touch);
    let panel = files_panel::panel(t("instanceShell.rightPanel.tabs.files")).child(surface);
    files_panel::with_overlays(panel, overlays)
}

/// Workspace tree surface and hoisted action overlays for composition inside `git::panel`.
pub(crate) fn tree_with_overlays(s: &State, width: f32, touch: bool) -> (El, Vec<El>) {
    layout::with_source_palette(|| tree_surface(s, width, touch))
}

fn tree_surface(s: &State, width: f32, touch: bool) -> (El, Vec<El>) {
    let Some(ui) = &s.files else {
        return (rune::el(), Vec::new());
    };
    let scope = s.input_scope.clone();
    let active_locale = crate::strings::locale();
    let rtl = rune_theme_codenomad::catalogue::direction(active_locale) == "rtl";
    let directory = ui.tree.directory();
    let search_bar = super::content_search::bar(s, ui, touch, rtl);
    let validation = super::content_search::validation_error(ui, rtl);
    if ui.content_search.shows_results_pane() {
        let surface = files_panel::pane_column()
            .key("files-panel")
            .child(search_bar)
            .children(validation)
            .child(super::content_search::results_pane(s, ui, touch, rtl));
        let surface = if ui.shell_managed {
            surface
        } else {
            surface.reading_surface()
        };
        return (
            files_panel::pane_column()
                .key(format!("workspace-checkout-{directory}"))
                .child(surface),
            Vec::new(),
        );
    }
    let count = ui.rows.len();
    let rows_version = (
        ui.rows_version,
        ui.rows.as_ptr() as usize,
        count,
        ui.rows.first().map(|row| row.entry.path.as_str()),
        ui.rows.last().map(|row| row.entry.path.as_str()),
    );
    let row_scope = scope.clone();
    let tree = workspace_tree::rows(
        count,
        move |s: &State, i| {
            s.files.as_ref().and_then(|ui| ui.rows.get(i)).map_or_else(
                || Cow::Owned(format!("file-row-missing-{i}")),
                |row| Cow::Owned(format!("file-row-{}", row.entry.path)),
            )
        },
        move |s: &State, i| {
            let Some(ui) = &s.files else {
                return rune::el();
            };
            let Some(row) = ui.rows.get(i) else {
                return rune::el();
            };
            crate::strings::with_locale(active_locale, || {
                let path = row.entry.path.clone();
                let folder = row.entry.kind == codenomad_client::files::EntryKind::Directory;
                let expandable = row.expanded.is_some();
                let legacy_eye = !ui.shell_managed && !folder;
                let actions = if ui.shell_managed {
                    let (actions, _) = super::actions::row(s, ui, row, width, touch);
                    Some(actions)
                } else {
                    legacy_eye.then(|| {
                        let active = ui.previews(&path);
                        let invoke = std::rc::Rc::new(screen::action_tx(&row_scope, {
                            let path = path.clone();
                            let directory = ui.tree.directory().to_owned();
                            move |s, tx| match s
                                .files
                                .as_mut()
                                .and_then(|ui| ui.toggle_preview(&directory, &path))
                            {
                                Some(true) => {
                                    #[cfg(target_arch = "wasm32")]
                                    super::refresh_browser_file_wrap(s);
                                    if let Some(ui) = &mut s.workspace {
                                        ui.close_mission_reader();
                                    }
                                }
                                Some(false) => {
                                    let bounds = s.tool_diff_preferences.history_bounds.get();
                                    s.transcript_display.reading_mut().restore_position(
                                        s.reader.as_ref(),
                                        bounds,
                                        tx,
                                    );
                                }
                                _ => {}
                            }
                        }));
                        let click = invoke.clone();
                        let disabled = ui.stopped;
                        theme::eye(
                            &format!("{} · {}", t("filesPanel.viewer"), path),
                            disabled,
                            active,
                            move |s, tx| click(s, tx),
                        )
                        .key(format!("file-eye-{path}"))
                        .on_key(move |s: &mut State, key, tx| match key.key {
                            rune::Key::Enter if !disabled && key.mods == rune::Mods::default() => {
                                if !tx.key_repeat() {
                                    invoke(s, tx);
                                }
                                true
                            }
                            rune::Key::Up
                            | rune::Key::Down
                            | rune::Key::Left
                            | rune::Key::Right
                            | rune::Key::Home
                            | rune::Key::End => true,
                            _ => false,
                        })
                    })
                };
                workspace_tree::row(
                    rtl,
                    workspace_tree::Row {
                        label: &row.entry.name,
                        depth: row.depth as u32,
                        selected: ui.tree.selected() == Some(path.as_str()),
                        expanded: row.expanded,
                        pos_in_set: Some((row.pos_in_set, row.set_size)),
                        icon: workspace_tree::entry_icon(
                            &row.entry.name,
                            folder.then_some(row.expanded.unwrap_or(false)),
                        ),
                        busy: row.busy,
                        actions,
                    },
                )
                .key(format!("file-row-{path}"))
                .help(&path)
                .on_key({
                    let scope = row_scope.clone();
                    let path = path.clone();
                    let row_key = format!("file-row-{path}");
                    move |s: &mut State, key, tx| {
                        tx.focused() == Some(row_key.as_str())
                            && s.current_scope(&scope)
                            && s.files
                                .as_mut()
                                .is_some_and(|ui| ui.navigate_event(&path, key, rtl, tx))
                    }
                })
                .on_press(screen::action(&row_scope, move |s| {
                    if let Some(ui) = &mut s.files {
                        ui.select(path.clone(), expandable);
                    }
                }))
            })
        },
    )
    .key("workspace-tree")
    .role("tree")
    .focus_group()
    .label(t("filesPanel.workspace"))
    .virtual_rows_version(rows_version);
    let overlays: Vec<El> = ui
        .shell_managed
        .then(|| super::actions::open_overlay(s, ui, width, touch))
        .flatten()
        .into_iter()
        .collect();
    let mut status = Vec::new();
    if let Some((success, message)) = &ui.actions.notice {
        status.push(if *success {
            feedback::status_note(message)
        } else {
            feedback::error_note(message)
        });
    }
    let name = codenomad_client::server_path_basename(directory);
    for (path, error) in ui.listing_errors() {
        let message = super::super::errors::format_listing_error(path, name, error);
        let press = screen::action_tx(&scope, {
            let path = path.to_owned();
            let directory = directory.to_owned();
            move |s, _| {
                if let Some(ui) = &mut s.files {
                    ui.retry_listing(&directory, &path);
                }
            }
        });
        status.push(feedback::error_note(message));
        let control = layout::button_tx(
            t("instanceShell.rightPanel.actions.refresh"),
            ui.stopped,
            press,
        )
        .key(format!("file-retry-{path}"));
        status.push(layout::action_row().pad(Space::Md).child(control));
    }
    if ui.tree.busy(".") {
        status.push(feedback::status_note(t("instanceInfo.loading")));
    }
    let contents = workspace_tree::workspace_body(
        workspace_tree::root(name, directory).key("file-tree-root"),
        tree,
        status,
    );
    let surface = files_panel::pane_column()
        .key("files-panel")
        .child(search_bar)
        .children(validation)
        .children(super::content_search::saved_results_bar(s, ui, touch, rtl))
        .child(
            files_panel::saved_scroll::<State>("workspace-tree-scroll", &ui.tree_scroll)
                .child(contents)
                .hover_scrollbar(),
        );
    let surface = if ui.shell_managed {
        surface
    } else {
        surface.reading_surface()
    };
    (
        files_panel::pane_column()
            .key(format!("workspace-checkout-{directory}"))
            .child(surface),
        overlays,
    )
}
