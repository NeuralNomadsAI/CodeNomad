use super::{State, document_action_tx, layout, t, theme};
use crate::files::{Ui, document::editor::Decision};
use crate::settings::shortcuts;
use rune::{El, TextEdit};
use rune_theme_codenomad::layout::Layout;

pub(super) fn source(
    s: &State,
    ui: &Ui,
    path: &str,
    view_width: Option<f32>,
    highlights: Option<theme::SearchHighlights<'_>>,
    actions: &mut Vec<El>,
) -> Option<El> {
    let editable = ui.document.editable();
    let folds = ui.document.folding(path);
    if !editable && !folds.has_regions() {
        return None;
    }
    let dark = layout::dark();
    let wrap = crate::workspace::file_wrap(s);
    let scope = ui.document.scope();
    if editable {
        let disabled = !ui.document.writable();
        let save = |ui: &mut Ui, _: &mut rune::Tx| ui.save_document(ui.document.scope());
        actions.push(
            theme::editor::save(
                dark,
                t("instanceShell.rightPanel.actions.save"),
                &shortcuts::save_label(s),
                disabled,
                document_action_tx(s, save),
            )
            .key("file-save"),
        );
    }

    let edit = ui.document.edit();
    let viewport = ui.document.source_viewport();
    let scroll_key = format!("file-source-scroll-{scope}");
    let projection = folds.projected.clone();
    let revision = ui.document.revision();
    let search_open = ui.presentation.search.open;
    if folds.has_regions() && !search_open {
        for (collapse, key, label) in [
            (true, "file-fold-all", "filesPanel.fold.all"),
            (false, "file-unfold-all", "filesPanel.unfold.all"),
        ] {
            actions.push(
                super::git_panel::toolbar_button(
                    t(label),
                    !collapse && projection.is_none(),
                    document_action_tx(s, move |ui, _| {
                        if ui.document.revision() == revision && !ui.presentation.search.open {
                            ui.document.change_folding(None, collapse);
                        }
                    }),
                )
                .key(key),
            );
        }
        if editable && projection.is_some() {
            actions.push(
                super::git_panel::toolbar_button(
                    t("window.menu.edit"),
                    false,
                    document_action_tx(s, move |ui, tx| {
                        if ui.document.revision() == revision && ui.document.editable() {
                            ui.document.change_folding(None, false);
                            tx.focus("file-editor", false);
                        }
                    }),
                )
                .key("file-fold-edit"),
            );
        }
    }
    Some(theme::hold_source(
        &scroll_key,
        (
            std::rc::Rc::as_ptr(&s.input_scope),
            scope,
            path,
            edit,
            edit.affinity as u8,
            wrap,
            view_width.map(f32::to_bits),
            highlights.map(|h| (h.ranges, h.active)),
            viewport.reflow(),
            folds.generation(),
            (search_open, editable),
            crate::strings::locale(),
        ),
        || {
            let shown = projection
                .as_deref()
                .map_or(edit.text.as_str(), |p| &p.text);
            let lines = projection.as_deref().map(|p| p.lines.as_slice());
            let body = if editable && projection.is_none() {
                editor(s, ui, path, wrap, view_width, highlights)
            } else {
                let source = theme::editor::projected_source(dark, path, shown, wrap, highlights);
                if editable {
                    track_projected_selection(source, s, revision, folds.generation())
                } else {
                    source
                }
            };
            let source_layout =
                theme::editor::SourceLayout::new(dark, &edit.text, wrap, view_width);
            let reflow = viewport.reflow();
            let restore = document_action_tx(s, {
                let viewport = viewport.clone();
                let scroll_key = scroll_key.clone();
                let projection = projection.clone();
                move |ui, tx| {
                    if viewport.reflow() == reflow && (!wrap || view_width.is_some()) {
                        let (shown, lines) = projection.as_deref().map_or_else(
                            || (ui.document.edit().text.as_str(), None),
                            |p| (p.text.as_str(), Some(p.lines.as_slice())),
                        );
                        viewport.restore_projected(&scroll_key, shown, source_layout, lines, tx);
                    }
                }
            });
            let watch = rune::el()
                .key(format!(
                    "{scroll_key}-anchor-{reflow}-{}",
                    source_layout.width_key()
                ))
                .on_layout_tx(move |s, _, tx| restore(s, tx));
            let view = if folds.has_regions() && !search_open {
                let locale = crate::strings::locale();
                let input_scope = s.input_scope.clone();
                let gutter = theme::editor::fold_gutter(
                    dark,
                    shown,
                    source_layout,
                    theme::editor::FoldGutter {
                        ends: folds.ends(),
                        closed: folds.collapsed(),
                        visible: lines,
                    },
                    move |line, closed| {
                        rune_theme_codenomad::catalogue::format(
                            locale,
                            if closed {
                                "filesPanel.unfold.line"
                            } else {
                                "filesPanel.fold.line"
                            },
                            &[("line", &line.to_string())],
                        )
                    },
                    move |s: &mut State, line, _| {
                        if s.current_scope(&input_scope)
                            && let Some(ui) = &mut s.files
                            && ui.document.scope() == scope
                            && ui.document.revision() == revision
                            && !ui.presentation.search.open
                        {
                            ui.document.change_folding(Some(line), false);
                        }
                    },
                );
                theme::editor::source_frame(dark, body, gutter, wrap, watch)
            } else {
                theme::editor::editor_view(dark, body, shown, wrap, view_width, watch)
            };
            let view = view
                .key(scroll_key.as_str())
                .on_scroll_offset(move |scroll| viewport.observe(scroll.offset, source_layout));
            let view = if wrap {
                view.hover_scrollbar()
            } else {
                view.hover_scrollbars_xy()
            };
            if editable && projection.is_some() {
                let save = document_action_tx(s, |ui, _| ui.save_document(ui.document.scope()));
                view.on_key(move |s, key, tx| {
                    if !shortcuts::matches_save(s, key, tx) {
                        return false;
                    }
                    if !tx.key_repeat() {
                        save(s, tx);
                    }
                    true
                })
            } else {
                view
            }
        },
    ))
}

fn editor(
    s: &State,
    ui: &Ui,
    path: &str,
    wrap: bool,
    view_width: Option<f32>,
    highlights: Option<theme::SearchHighlights<'_>>,
) -> El {
    let dark = layout::dark();
    let scope = ui.document.scope();
    let input_scope = s.input_scope.clone();
    theme::editor::field_with_highlights(
        dark,
        path,
        ui.document.edit(),
        path,
        wrap,
        view_width,
        highlights,
    )
    .on_edit(move |s: &mut State| -> &mut TextEdit {
        if s.current_scope(&input_scope)
            && let Some(ui) = &mut s.files
        {
            return ui.document.input(scope);
        }
        *s.rejected_edit = TextEdit::new("");
        &mut s.rejected_edit
    })
    .on_change(document_action_tx(s, |ui, tx| {
        ui.document.changed(ui.document.scope());
        ui.presentation.copied_until = None;
        if ui.presentation.search.open {
            ui.presentation
                .search
                .sync(&ui.document.edit().text, ui.document.revision());
        }
        tx.wake_after(std::time::Duration::ZERO);
    }))
    .on_submit(document_action_tx(s, |ui, tx| {
        let scope = ui.document.scope();
        ui.document.input(scope).insert("\n");
        ui.document.changed(scope);
        ui.presentation.copied_until = None;
        if ui.presentation.search.open {
            ui.presentation
                .search
                .sync(&ui.document.edit().text, ui.document.revision());
        }
        tx.wake_after(std::time::Duration::ZERO);
    }))
    .on_key({
        let save = document_action_tx(s, |ui, _| ui.save_document(ui.document.scope()));
        let open_search = document_action_tx(s, move |ui, tx| super::open_search(ui, wrap, tx));
        move |s: &mut State, key, tx| {
            let composing = s
                .files
                .as_ref()
                .is_some_and(|ui| ui.document.edit().is_composing());
            if !composing && super::is_find_shortcut(key) {
                if !tx.key_repeat() {
                    open_search(s, tx);
                }
                return true;
            }
            if !composing && shortcuts::matches_save(s, key, tx) {
                if !tx.key_repeat() {
                    save(s, tx);
                }
                return true;
            }
            false
        }
    })
    .build(&theme::editor::code_kit(dark))
    .key("file-editor")
}

fn track_projected_selection(source: El, s: &State, revision: u64, generation: u64) -> El {
    let scope = s.files.as_ref().map(|ui| ui.document.scope());
    let input_scope = s.input_scope.clone();
    let track = std::rc::Rc::new(move |s: &mut State, anchor, focus, tx: &mut rune::Tx| {
        if s.current_scope(&input_scope)
            && let Some(ui) = &mut s.files
            && Some(ui.document.scope()) == scope
            && ui.document.revision() == revision
        {
            ui.document
                .track_projected_selection(generation, anchor, focus);
            tx.live_only();
        }
    });
    source
        .on_selection_change({
            let track = track.clone();
            move |s: &mut State, change, tx| {
                if let Some(selection) = change.selection()
                    && let Some(text) = selection
                        .texts()
                        .iter()
                        .find(|text| text.key() == Some("file-source-text"))
                {
                    let range = text.range();
                    let (anchor, focus) = if selection.backward() {
                        (range.end, range.start)
                    } else {
                        (range.start, range.end)
                    };
                    track(s, anchor, focus, tx);
                }
            }
        })
        .on_background_press(move |_: &mut State, tx: &mut rune::Tx| {
            if tx.text_selection().is_none()
                && let Some(point) = tx.press_point()
            {
                let track = track.clone();
                tx.text_offset_at(
                    "file-source-text",
                    point.window_x,
                    point.window_y,
                    move |s, byte, tx| {
                        if let Some(byte) = byte {
                            track(s, byte, byte, tx);
                        }
                    },
                );
            }
        })
}

pub(super) fn decision(s: &State, ui: &Ui) -> Option<El> {
    let prompt = ui.document.confirmation()?;
    let (message, cancel, confirm) = match prompt.decision {
        Decision::Overwrite => (
            "instanceShell.rightPanel.actions.conflict.message",
            "instanceShell.rightPanel.actions.conflict.cancelLabel",
            "instanceShell.rightPanel.actions.conflict.confirmLabel",
        ),
        Decision::Discard => (
            "instanceShell.rightPanel.actions.refreshDirty.message",
            "instanceShell.rightPanel.actions.refreshDirty.cancelLabel",
            "instanceShell.rightPanel.actions.refreshDirty.confirmLabel",
        ),
    };
    let scope = s.input_scope.clone();
    let document = ui.document.scope();
    Some(theme::editor::confirmation_danger(
        layout::dark(),
        t(message),
        t(cancel),
        t(confirm),
        move |s: &mut State, accept, tx| {
            if s.current_scope(&scope)
                && let Some(ui) = &mut s.files
                && ui.document.scope() == document
            {
                ui.confirm_document(prompt.id, accept);
                tx.wake_after(std::time::Duration::ZERO);
            }
        },
    ))
}
