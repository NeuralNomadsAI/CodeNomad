use super::{
    attach_path_to_composer, document_action_tx, document_state_action_tx, editor,
    is_find_shortcut, markdown, open_search, reader_action, search,
};
use crate::{
    State,
    files::{
        Ui,
        document::{self, Format},
        errors, html_preview,
        presentation::Kind,
    },
    strings::t,
};
use rune::El;
use rune_theme_codenomad::{
    Space, document_reader as theme, feedback,
    layout::{self, Layout},
    window_control::{CloseKind, close_button},
};

const COPY_FEEDBACK_SECONDS: f64 = 2.0;

fn video_error(s: &State, ui: &Ui) -> El {
    let message = feedback::error_note(t("filesPanel.video.failed"));
    if !ui.local || !s.workspace_open.can_open_worktree(s) {
        return message;
    }
    let open = document_state_action_tx(s, |s, _| {
        let Some(target) = s
            .files
            .as_ref()
            .filter(|ui| ui.local && ui.reader.video.as_ref().is_some_and(|v| v.failed()))
            .and_then(|ui| ui.reader.target())
        else {
            return;
        };
        if s.workspace_open.can_open_worktree(s) {
            let path = if codenomad_client::files::host_path(&target.directory, &target.path) {
                target.path.clone()
            } else {
                std::path::Path::new(&target.directory)
                    .join(&target.path)
                    .to_string_lossy()
                    .into_owned()
            };
            (s.workspace_open.open_local_path_fn())(
                s,
                path,
                crate::platform::workspace_open::LocalPathKeep::None,
                None,
            );
        }
    });
    rune::col().full_width().child(message).child(
        layout::action_row().pad(Space::Md).child(
            rune_theme_codenomad::button::toolbar_button(
                t("instanceShell.filesShell.actions.openDefault"),
                false,
                open,
            )
            .key("file-video-open-default"),
        ),
    )
}

pub(super) fn content(s: &State, attach: super::AttachHooks) -> El {
    let Some(ui) = &s.files else {
        return rune::el();
    };
    let Some(target) = ui.reader.target() else {
        return rune::el();
    };
    let wrap = s.shell.file_wrap;
    let scope = ui.document.scope();
    let view_width = ui.reader_width;
    let outside = codenomad_client::files::host_path(&target.directory, &target.path);
    let mut actions = vec![reader_action(
        s,
        "file-refresh",
        t("instanceShell.rightPanel.actions.refresh"),
        ui.reader.busy() || ui.document.pending(),
        |ui, _| ui.refresh_document(ui.document.scope()),
    )];
    let mut content_view = rune::el();
    let mut folded_read_only = false;
    let kind = ui.document_kind();
    if let Some(kind) = kind {
        content_view = match kind {
            Kind::Video if ui.reader.video.as_ref().is_some_and(|v| v.failed()) => {
                video_error(s, ui)
            }
            Kind::Video => {
                let owner = s.input_scope.clone();
                let detached = ui.detached;
                let Some(video) = &ui.reader.video else {
                    return rune::el();
                };
                theme::playback(&video.player, crate::strings::locale(), move |s: &State| {
                    s.files
                        .as_ref()
                        .filter(|ui| {
                            s.current_scope(&owner)
                                && ui.document.scope() == scope
                                && ui.detached == detached
                        })
                        .and_then(|ui| ui.reader.video.as_ref())
                        .map(|video| video.player.clone())
                })
            }
            Kind::Binary => feedback::status_note(t("filesPanel.binary")),
            Kind::Image => match ui.presentation.image.as_ref() {
                Some(image) if image.error().is_some() => {
                    feedback::error_note(t("toolCall.image.unavailable"))
                }
                Some(image) if image.is_ready() => {
                    let id = image.id();
                    let owner = s.input_scope.clone();
                    theme::image(
                        image,
                        &target.path,
                        crate::strings::locale(),
                        &ui.presentation.image_zoom,
                        move |s: &mut State| {
                            if s.current_scope(&owner)
                                && let Some(ui) = &mut s.files
                                && ui.document.scope() == scope
                                && ui
                                    .presentation
                                    .image
                                    .as_ref()
                                    .is_some_and(|im| im.id() == id)
                            {
                                return ui.presentation.image_zoom.as_mut();
                            }
                            // A late layout or drag from a closed reader has no live target.
                            s.rejected_zoom.get_or_insert_with(Box::default).as_mut()
                        },
                    )
                }
                _ => feedback::status_note(t("instanceInfo.loading")),
            },
            Kind::Text(format) => {
                let text = ui.document.edit().text.as_str();
                let previewable = match format {
                    Format::Source => false,
                    Format::Html => html_preview::supported(),
                    Format::Markdown | Format::Mermaid => true,
                };
                if previewable {
                    actions.push(reader_action(
                        s,
                        "file-source-toggle",
                        t(if !ui.presentation.source {
                            "instanceShell.filesShell.showSource"
                        } else if format == Format::Mermaid {
                            "markdown.mermaid.preview"
                        } else if format == Format::Html {
                            "instanceShell.filesShell.previewHtml"
                        } else {
                            "instanceShell.filesShell.previewMarkdown"
                        }),
                        false,
                        |ui, _| {
                            ui.presentation.source = !ui.presentation.source;
                            if ui.presentation.source {
                                ui.presentation.rendered_scroll.retain_for_remount();
                                ui.pictures.suspend();
                            } else {
                                ui.presentation.search.open = false;
                                if ui.document_kind() != Some(Kind::Text(Format::Html)) {
                                    ui.presentation.rendered_scroll.retain_for_remount();
                                }
                            }
                        },
                    ));
                }
                let source = ui.presentation.source || !previewable;
                let highlights =
                    (source && ui.presentation.search.open).then(|| theme::SearchHighlights {
                        ranges: ui.presentation.search.ranges(),
                        active: ui.presentation.search.active_index(),
                    });
                let copied = ui.presentation.is_copied(ui.clock());
                let field = source.then(|| {
                    if ui.document.editable() && !ui.presentation.search.open {
                        folded_read_only = ui.document.folding(&target.path).projected.is_some();
                    }
                    editor::source(s, ui, &target.path, view_width, highlights, &mut actions)
                });
                actions.push(
                    theme::search_button(
                        t("messageSection.search.count.empty"),
                        ui.presentation.search.open,
                        document_action_tx(s, move |ui, tx| {
                            if ui.presentation.search.open {
                                ui.presentation.search.close(tx);
                            } else {
                                open_search(ui, wrap, tx);
                            }
                        }),
                    )
                    .key("file-search-toggle"),
                );
                actions.push(
                    theme::copy_button(
                        t(if copied {
                            "markdown.codeBlock.copy.copied"
                        } else {
                            "markdown.codeBlock.copy.label"
                        }),
                        copied,
                        document_action_tx(s, |ui, tx| {
                            tx.copy(&ui.document.edit().text);
                            ui.presentation.copied_until = Some(ui.clock() + COPY_FEEDBACK_SECONDS);
                            tx.wake_after(std::time::Duration::from_secs_f64(
                                COPY_FEEDBACK_SECONDS,
                            ));
                        }),
                    )
                    .key("file-copy-content"),
                );
                if !s.screen.is_launcher() && !outside {
                    let attach_dir = target.directory.clone();
                    let attach_path = target.path.clone();
                    actions.push(
                        theme::attach_button(
                            t("instanceShell.gitChanges.actions.insertContext"),
                            document_state_action_tx(s, move |s, tx| {
                                attach_path_to_composer(
                                    s,
                                    &attach_dir,
                                    &attach_path,
                                    false,
                                    attach,
                                    tx,
                                );
                            }),
                        )
                        .key("file-attach-composer"),
                    );
                }
                if let Some(field) = field {
                    let wrap = s.shell.file_wrap;
                    actions.push(
                        theme::wrap_button(
                            t(if wrap {
                                "instanceShell.filesShell.disableWordWrap"
                            } else {
                                "instanceShell.filesShell.enableWordWrap"
                            }),
                            wrap,
                            document_state_action_tx(s, |s, _| super::toggle_file_wrap(s)),
                        )
                        .key("file-wrap"),
                    );
                    field
                } else if format == Format::Html {
                    let owner = s.input_scope.clone();
                    let detached = ui.detached;
                    theme::html_preview_viewport(html_preview::VIEWPORT_KEY, &target.path)
                        .on_layout_tx(move |s: &mut State, rect, tx| {
                            if s.current_scope(&owner)
                                && s.files.as_ref().is_some_and(|ui| {
                                    ui.document.scope() == scope && ui.detached == detached
                                })
                            {
                                html_preview::measure(s, rect, tx);
                            } else {
                                tx.live_only();
                            }
                        })
                } else {
                    markdown::rendered_viewport(s, ui, format, text, scope, view_width)
                }
            }
        };
    }
    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    if s.preview.window.is_some() && html_preview::can_transfer(s) {
        let detached = ui.detached;
        actions.push(
            rune_theme_codenomad::web_preview::detach_button(
                t(if detached {
                    "sessionPreview.redock"
                } else {
                    "sessionPreview.detach"
                }),
                detached,
                document_state_action_tx(s, move |s, tx| {
                    crate::files::detached::toggle(s, attach, detached, tx);
                }),
            )
            .keeps_text_selection()
            .key("file-detach"),
        );
    }
    let close = document_state_action_tx(s, |s, tx| {
        if let Some(ui) = &mut s.files {
            ui.close_reader();
        } else {
            return;
        }
        super::return_to_chat(s, tx);
    });
    let close_label = if s.screen.is_launcher() {
        t("sessionPreview.close")
    } else {
        t("gitPanel.backChat")
    };
    let close_btn = close_button(CloseKind::Window, close_label, close).key("file-close");
    let read_only = !matches!(kind, Some(Kind::Text(_))) || !ui.document.editable();
    let status = match (ui.document.dirty(), read_only, folded_read_only) {
        (true, true, _) => Some(format!(
            "{} · {}",
            t("settings.configFiles.state.unsaved"),
            t("filesPanel.readOnly")
        )),
        (true, false, true) => Some(format!(
            "{} · {} · {}",
            t("settings.configFiles.state.unsaved"),
            t("commands.common.collapsed"),
            t("filesPanel.readOnly")
        )),
        (true, false, false) => Some(t("settings.configFiles.state.unsaved").into()),
        (false, true, _) => Some(t("filesPanel.readOnly").into()),
        (false, false, true) => Some(format!(
            "{} · {}",
            t("commands.common.collapsed"),
            t("filesPanel.readOnly")
        )),
        (false, false, false) => None,
    };
    let error = if ui.document.project_error() {
        Some(t("directoryBrowser.load.errorFallback").into())
    } else {
        match ui.document.error() {
            Some(conflict @ document::store::Error::Conflict(_)) => {
                Some(errors::format_save_error(&conflict))
            }
            save_error => ui
                .reader
                .error()
                .map(errors::format_preview_error)
                .or_else(|| save_error.map(|error| errors::format_save_error(&error))),
        }
    };
    let search_bar = (ui.presentation.search.open && matches!(kind, Some(Kind::Text(_))))
        .then(|| search::bar(s, ui, scope, wrap));
    let key_open_search = document_action_tx(s, move |ui, tx| open_search(ui, wrap, tx));
    let key_close_search = document_action_tx(s, |ui, tx| ui.presentation.search.close(tx));
    theme::surface()
        .key(format!("file-reader-{scope}"))
        .role("region")
        .label(t("filesPanel.viewer"))
        .on_key(move |s: &mut State, key, tx| {
            if is_find_shortcut(key)
                && s.files
                    .as_ref()
                    .is_some_and(|ui| matches!(ui.document_kind(), Some(Kind::Text(_))))
            {
                if !tx.key_repeat() {
                    key_open_search(s, tx);
                }
                return true;
            }
            if key.key == rune::Key::Escape
                && key.mods == rune::Mods::default()
                && s.files.as_ref().is_some_and(|ui| {
                    ui.presentation.search.open && !ui.presentation.search.query.is_composing()
                })
            {
                if !tx.key_repeat() {
                    key_close_search(s, tx);
                }
                return true;
            }
            false
        })
        .child(theme::header(
            &target.path,
            if outside { "" } else { &target.directory },
            status.as_deref(),
            actions,
            (!ui.detached).then_some(close_btn),
        ))
        .children(search_bar)
        .children(error.map(|message| {
            rune::col()
                .full_width()
                .child(feedback::error_note(message))
                .child(layout::action_row().pad(Space::Md).child(reader_action(
                    s,
                    "file-error-refresh",
                    t("instanceShell.rightPanel.actions.refresh"),
                    ui.reader.busy() || ui.document.pending(),
                    |ui, _| ui.refresh_document(ui.document.scope()),
                )))
        }))
        .children(
            ui.document
                .not_retained()
                .then(|| feedback::error_note(t("filesPanel.draftLimit"))),
        )
        .children(
            (ui.reader.busy() && ui.reader.preview().is_none() && ui.reader.video.is_none())
                .then(|| feedback::status_note(t("instanceInfo.loading"))),
        )
        .child(content_view.remaining())
        .children(editor::decision(s, ui))
}
