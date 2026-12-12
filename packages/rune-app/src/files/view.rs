use super::{document::Format, presentation::Kind};
use crate::{State, screen, strings::t};
use rune::El;
use rune_theme_codenomad::{
    Space, document_reader as theme, git_panel,
    layout::{self, Layout},
};

mod actions;
pub(super) use actions::poll_notices;
mod editor;
mod tree;
pub(super) use actions::Actions;
pub(super) use actions::poll as poll_actions;
pub(crate) use tree::tree;

pub fn toggle(s: &State) -> El {
    let Some(ui) = &s.files else {
        return rune::el();
    };
    if ui.shell_managed {
        return rune::el();
    }
    let drawer = ui.drawer();
    let disabled = ui.stopped || (!drawer.room && !ui.panel);
    let toggle = std::rc::Rc::new(screen::action_tx(&s.input_scope, |s, _| {
        if let Some(ui) = &mut s.files {
            if ui.panel || ui.drawer().room {
                ui.show(!ui.panel);
            }
        }
    }));
    let press = toggle.clone();
    let control = layout::disclosure_button_tx(
        t(if !drawer.room && !ui.panel {
            "filesPanel.widenWindow"
        } else if ui.panel {
            "instanceShell.filesShell.hideFiles"
        } else {
            "instanceShell.filesShell.showFiles"
        }),
        disabled,
        drawer.pinned,
        move |s, tx| press(s, tx),
    )
    .key("files-toggle");
    if disabled {
        control
    } else {
        activate_enter(control, move |s, tx| toggle(s, tx))
    }
}
fn document_action_tx(
    s: &State,
    run: impl Fn(&mut super::Ui, &mut rune::Tx) + 'static,
) -> impl Fn(&mut State, &mut rune::Tx) + 'static {
    document_state_action_tx(s, move |s, tx| {
        if let Some(ui) = &mut s.files {
            run(ui, tx);
        }
    })
}

fn document_state_action_tx(
    s: &State,
    run: impl Fn(&mut State, &mut rune::Tx) + 'static,
) -> impl Fn(&mut State, &mut rune::Tx) + 'static {
    let scope = s.files.as_ref().map(|ui| ui.document.scope());
    screen::action_tx(&s.input_scope, move |s, tx| {
        if s.files
            .as_ref()
            .is_some_and(|ui| scope == Some(ui.document.scope()))
        {
            run(s, tx);
        }
    })
}

#[cfg(target_arch = "wasm32")]
fn refresh_browser_file_wrap(s: &mut State) {
    if let Some(wrap) = crate::platform::storage::browser_file_wrap() {
        s.shell.file_wrap = wrap;
    }
}
fn reader_action(
    s: &State,
    key: &str,
    label: &str,
    disabled: bool,
    run: fn(&mut super::Ui, &mut rune::Tx),
) -> El {
    git_panel::toolbar_button(label, disabled, document_action_tx(s, run)).key(key)
}
fn activate_enter(control: El, enter: impl Fn(&mut State, &mut rune::Tx) + 'static) -> El {
    control.on_key(move |s: &mut State, key, tx| {
        if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
            return false;
        }
        if !tx.key_repeat() {
            enter(s, tx);
        }
        true
    })
}
fn document_link(s: &State) -> impl Fn(&mut State, &str, &mut rune::Tx) + 'static {
    let input_scope = s.input_scope.clone();
    let document = s
        .files
        .as_ref()
        .map(|ui| (ui.document.scope(), ui.document.revision()));
    move |s, url, tx| {
        if s.current_scope(&input_scope)
            && let Some(ui) = s.files.as_ref().filter(|ui| {
                !ui.stopped
                    && !ui.presentation.source
                    && document == Some((ui.document.scope(), ui.document.revision()))
                    && ui.reader.target().is_some()
            })
        {
            ui.reader_link(url, tx);
        }
    }
}
const COPY_FEEDBACK_SECONDS: f64 = 2.0;

pub(super) fn is_find_shortcut(key: &rune::KeyEvent) -> bool {
    let is_f = match &key.key {
        rune::Key::Command(ch) => ch.eq_ignore_ascii_case(&'f'),
        rune::Key::Text(ch) => ch.eq_ignore_ascii_case("f"),
        _ => false,
    };
    let primary_alone = key.mods.primary()
        && !key.mods.alt
        && !key.mods.shift
        && !(cfg!(target_os = "macos") && key.mods.ctrl);
    is_f && primary_alone
}

fn reader_view_width(ui: &super::Ui) -> Option<f32> {
    let drawer = ui.drawer();
    ui.reader_width.or_else(|| {
        ui.host_width.map(|width| {
            if !ui.shell_managed && drawer.pinned {
                width - drawer.width
            } else {
                width
            }
        })
    })
}

fn scroll_to_match(ui: &super::Ui, offset: usize, dark: bool, wrap: bool, tx: &mut rune::Tx) {
    let text = &ui.document.edit().text;
    let source_layout = theme::editor::SourceLayout::new(dark, text, wrap, reader_view_width(ui));
    let line_px = theme::source_font(dark).line_px();
    let (x, y) = source_layout
        .offset_position(text, offset)
        .unwrap_or((0.0, 0.0));
    let scroll_x = if wrap { 0.0 } else { (x - 40.0).max(0.0) };
    let scroll_y = (y - 2.0 * line_px).max(0.0);
    let folded_source = ui
        .reader
        .target()
        .is_some_and(|target| ui.document.folding(&target.path).has_regions());
    let scroll_key = if ui.document.editable() || folded_source {
        ui.document
            .source_viewport()
            .prioritize_match([scroll_x, scroll_y]);
        format!("file-source-scroll-{}", ui.document.scope())
    } else {
        "file-source-scroll".to_owned()
    };
    tx.scroll_to_instant(&scroll_key, scroll_x, scroll_y);
}

pub(super) fn open_search(ui: &mut super::Ui, wrap: bool, tx: &mut rune::Tx) {
    if !matches!(ui.document_kind(), Some(Kind::Text(_))) {
        return;
    }
    if !ui.presentation.source {
        ui.presentation.source = true;
        ui.pictures.suspend();
    }
    if let Some(target) = ui.reader.target() {
        // Restore the remembered projection first, then reveal all search results.
        drop(ui.document.folding(&target.path));
        ui.document.change_folding(None, false);
    }
    let revision = ui.document.revision();
    let offset = {
        let ui = &mut *ui;
        ui.presentation
            .search
            .open(&ui.document.edit().text, revision, tx);
        ui.presentation.search.active_offset()
    };
    if let Some(offset) = offset {
        scroll_to_match(ui, offset, layout::dark(), wrap, tx);
    }
}

pub(crate) fn attach_path_to_composer(
    s: &mut State,
    directory: &str,
    path: &str,
    folder: bool,
    tx: &mut rune::Tx,
) {
    if s.screen.is_launcher() {
        return;
    }
    let trimmed = path.trim_start_matches("./").trim_end_matches('/');
    let normalized = if trimmed.is_empty() || trimmed == "." {
        "./".to_owned()
    } else {
        format!("./{trimmed}")
    };
    let plain_text = s.composer.shell_mode || !s.composer.picker.attachments_supported();
    let attached = if plain_text {
        false
    } else {
        let dir_seps = if directory.starts_with('/') {
            &['/'][..]
        } else {
            &['/', '\\'][..]
        };
        let base = directory.trim_end_matches(dir_seps);
        let absolute = if trimmed.is_empty() || trimmed == "." {
            format!("{base}/")
        } else {
            format!("{base}/{trimmed}")
        };
        let attachment = match codenomad_client::server_file_uri(&absolute) {
            Ok(uri) => {
                let label = trimmed.rsplit('/').next().unwrap_or(trimmed);
                crate::composer::draft::Attachment::Project {
                    name: if folder {
                        format!("{label}/")
                    } else {
                        label.to_owned()
                    },
                    path: normalized.clone(),
                    uri,
                    directory: folder,
                }
            }
            Err(_) => crate::composer::draft::Attachment::Path(normalized.clone()),
        };
        let already = s
            .composer
            .draft
            .attachments
            .iter()
            .any(|existing| match existing {
                crate::composer::draft::Attachment::Project {
                    path: p,
                    directory: d,
                    ..
                } => *p == normalized && *d == folder,
                crate::composer::draft::Attachment::Path(p) => *p == normalized,
                _ => false,
            });
        if already {
            true
        } else {
            let previous = (s.draft.clone(), s.composer.draft.clone());
            if s.composer.draft.attach_for(&s.draft, attachment) {
                if !crate::workspace::attachment_draft_admissible(s) {
                    s.draft = previous.0;
                    s.composer.draft = previous.1;
                    layout::announce_polite(tx, t("promptInput.attachFiles.errorTitle"));
                    false
                } else {
                    true
                }
            } else {
                layout::announce_polite(tx, t("promptInput.attachFiles.errorTitle"));
                false
            }
        }
    };
    let cursor = s.draft.range().0.min(s.draft.text.len());
    let needs_space = s
        .draft
        .text
        .get(..cursor)
        .and_then(|before| before.chars().last())
        .is_some_and(|ch| !ch.is_whitespace());
    let prefix = if needs_space { " " } else { "" };
    let token = if attached {
        if folder && trimmed != "." && !trimmed.is_empty() {
            format!("{prefix}@{trimmed}/ ")
        } else {
            format!("{prefix}@{normalized} ")
        }
    } else if folder && trimmed != "." && !trimmed.is_empty() {
        format!("{prefix}{normalized}/ ")
    } else {
        format!("{prefix}{normalized} ")
    };
    s.draft.insert(&token);
    crate::workspace::draft_changed(s, tx);
    tx.focus("composer", false);
}

pub(crate) fn reader(s: &State) -> El {
    layout::with_source_palette(|| reader_content(s))
}

pub(crate) fn in_shell(s: &State) -> El {
    let scope = s.input_scope.clone();
    reader(s)
        .remaining()
        .on_layout_tx(move |s: &mut State, [_, _, width, _], tx| {
            if s.current_scope(&scope)
                && width.is_finite()
                && width > 0.0
                && let Some(files) = &mut s.files
                && files.reader_width != Some(width)
            {
                files.reader_width = Some(width);
                tx.instant();
            }
        })
}

fn reader_content(s: &State) -> El {
    let Some(ui) = &s.files else {
        return rune::el();
    };
    let Some(target) = ui.reader.target() else {
        return rune::el();
    };
    let dark = layout::dark();
    let wrap = crate::workspace::file_wrap(s);
    let scope = ui.document.scope();
    let view_width = reader_view_width(ui);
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
            Kind::Binary => git_panel::note(t("filesPanel.binary"), "status"),
            Kind::Image => match ui.presentation.image.as_ref() {
                Some(image) if image.error().is_some() => {
                    git_panel::note(t("toolCall.image.unavailable"), "alert")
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
                _ => git_panel::note(t("instanceInfo.loading"), "status"),
            },
            Kind::Text(format) => {
                let text = ui.document.edit().text.as_str();
                let previewable = match format {
                    Format::Source => false,
                    Format::Html => super::html_preview::supported(),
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
                        |ui, tx| {
                            ui.presentation.source = !ui.presentation.source;
                            if ui.presentation.source {
                                ui.pictures.suspend();
                            } else {
                                ui.presentation.search.open = false;
                                if ui.document_kind() != Some(Kind::Text(Format::Html)) {
                                    tx.scroll_to_y(
                                        "file-rendered-scroll",
                                        ui.presentation.rendered_scroll.get(),
                                    );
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
                let field = if source {
                    if ui.document.editable() && !ui.presentation.search.open {
                        folded_read_only = ui.document.folding(&target.path).projected.is_some();
                    }
                    editor::source(s, ui, &target.path, view_width, highlights, &mut actions)
                } else {
                    None
                };
                actions.push(
                    theme::search_button(
                        dark,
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
                        dark,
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
                if !s.screen.is_launcher() {
                    let attach_dir = target.directory.clone();
                    let attach_path = target.path.clone();
                    actions.push(
                        theme::attach_button(
                            dark,
                            t("instanceShell.gitChanges.actions.insertContext"),
                            document_state_action_tx(s, move |s, tx| {
                                attach_path_to_composer(s, &attach_dir, &attach_path, false, tx);
                            }),
                        )
                        .key("file-attach-composer"),
                    );
                }
                if source {
                    let wrap = crate::workspace::file_wrap(s);
                    actions.push(
                        theme::wrap_button(
                            dark,
                            t(if wrap {
                                "instanceShell.filesShell.disableWordWrap"
                            } else {
                                "instanceShell.filesShell.enableWordWrap"
                            }),
                            wrap,
                            document_state_action_tx(s, |s, _| {
                                crate::workspace::toggle_file_wrap(s)
                            }),
                        )
                        .key("file-wrap"),
                    );
                    field.unwrap_or_else(|| {
                        theme::hold_source(
                            "file-source-scroll",
                            (
                                &target.path,
                                text,
                                wrap,
                                view_width.map(f32::to_bits),
                                highlights.map(|h| (h.ranges, h.active)),
                            ),
                            || {
                                let view = theme::source_view(
                                    dark,
                                    theme::source_with_highlights(
                                        dark,
                                        &target.path,
                                        text,
                                        wrap,
                                        view_width.map(|width| theme::source_width(dark, width)),
                                        highlights,
                                    ),
                                    wrap,
                                );
                                if wrap {
                                    view.hover_scrollbar()
                                } else {
                                    view.hover_scrollbars_xy()
                                }
                            },
                        )
                    })
                } else if format == Format::Html {
                    theme::html_preview_viewport(
                        dark,
                        super::html_preview::VIEWPORT_KEY,
                        &target.path,
                    )
                    .on_layout_tx(|s: &mut State, rect, tx| {
                        super::html_preview::measure(s, rect, tx);
                    })
                } else {
                    theme::rendered_viewport(
                        dark,
                        if format == Format::Mermaid {
                            theme::mermaid_frame(
                                dark,
                                theme::mermaid(dark, text)
                                    .map(|diagram| diagram.label(t("markdown.mermaid.diagram")))
                                    .unwrap_or_else(|reason| {
                                        let message =
                                            matches!(reason, theme::MermaidFallback::Failed)
                                                .then(|| t("markdown.mermaid.failed"));
                                        theme::mermaid_fallback(dark, message, text)
                                    }),
                            )
                        } else {
                            let unwrapped = ui.presentation.unwrapped_blocks.clone();
                            let input_scope = s.input_scope.clone();
                            let revision = ui.document.revision();
                            let pictures = ui.pictures.shown.clone();
                            rune::col()
                                .full_width()
                                .pad(Space::Lg)
                                .child(theme::markdown(
                                    dark,
                                    text,
                                    view_width,
                                    t("markdown.mermaid.diagram"),
                                    t("rune.details"),
                                    ui.presentation.details.clone(),
                                    document_link(s),
                                    move |index, _| !unwrapped.contains(&index),
                                    move |section, code| {
                                        code_controls(
                                            dark,
                                            &input_scope,
                                            scope,
                                            revision,
                                            section,
                                            code,
                                        )
                                    },
                                    move |source| pictures.get(source).cloned(),
                                ))
                        },
                    )
                    .key("file-rendered-scroll")
                    .on_layout_tx({
                        let arm = document_action_tx(s, |ui, tx| {
                            if !ui.presentation.source {
                                ui.document.restore_source_scroll();
                            }
                            tx.live_only();
                        });
                        move |s, _, tx| arm(s, tx)
                    })
                    .on_scroll_offset({
                        let offset = ui.presentation.rendered_scroll.clone();
                        move |scroll| offset.set(scroll.offset[1] as f32)
                    })
                    .on_key(|_: &mut State, key, tx| {
                        if matches!(&key.key, rune::Key::Text(text) if text == " ")
                            && !key.mods.alt
                            && !key.mods.ctrl
                            && !key.mods.cmd
                            && !key.mods.logo
                        {
                            tx.scroll_page(
                                "file-rendered-scroll",
                                if key.mods.shift { -1 } else { 1 },
                            );
                            return true;
                        }
                        false
                    })
                    .hover_scrollbar()
                }
            }
        };
    }
    let close = document_state_action_tx(s, |s, tx| {
        if let Some(ui) = &mut s.files {
            ui.close_reader();
            crate::chat::reading::restore_position(s, tx);
            tx.focus("composer", tx.focus_visible());
        }
    });
    use rune_theme_codenomad::window_control::{CloseKind, close_button};
    let close_btn =
        close_button(CloseKind::Window, t("gitPanel.backChat"), close).key("file-close");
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
            Some(conflict @ super::document::store::Error::Conflict(_)) => {
                Some(super::errors::format_save_error(&conflict))
            }
            save_error => ui
                .reader
                .error()
                .map(super::errors::format_preview_error)
                .or_else(|| save_error.map(|error| super::errors::format_save_error(&error))),
        }
    };
    let search_bar =
        (ui.presentation.search.open && matches!(kind, Some(Kind::Text(_)))).then(|| {
            let count_label = if ui.presentation.search.query_empty() {
                String::new()
            } else if ui.presentation.search.count() == 0 {
                t("messageSection.search.count.none").to_owned()
            } else {
                let current = ui.presentation.search.active_index().unwrap_or(0) + 1;
                let total = ui.presentation.search.count();
                t("messageSection.search.count.matches")
                    .replace("{current}", &current.to_string())
                    .replace("{total}", &total.to_string())
            };
            let input_scope = s.input_scope.clone();
            theme::search_bar(
                dark,
                &ui.presentation.search.query,
                t("messageSection.search.count.empty"),
                &count_label,
                ui.presentation.search.count() > 0,
                t("messageSection.search.previousAriaLabel"),
                t("messageSection.search.nextAriaLabel"),
                t("messageSection.search.closeAriaLabel"),
                t("sessionList.status.clear"),
                move |s: &mut State| -> &mut rune::TextEdit {
                    if s.current_scope(&input_scope)
                        && let Some(ui) = &mut s.files
                        && ui.document.scope() == scope
                    {
                        return &mut ui.presentation.search.query;
                    }
                    *s.rejected_edit = rune::TextEdit::new("");
                    &mut s.rejected_edit
                },
                document_action_tx(s, move |ui, tx| {
                    let revision = ui.document.revision();
                    let offset = {
                        let ui = &mut *ui;
                        ui.presentation
                            .search
                            .on_query_changed(&ui.document.edit().text, revision)
                    };
                    if let Some(offset) = offset {
                        scroll_to_match(ui, offset, dark, wrap, tx);
                    }
                }),
                document_action_tx(s, move |ui, tx| {
                    let revision = ui.document.revision();
                    let offset = {
                        let ui = &mut *ui;
                        ui.presentation
                            .search
                            .step(&ui.document.edit().text, revision, -1)
                    };
                    if let Some(offset) = offset {
                        scroll_to_match(ui, offset, dark, wrap, tx);
                    }
                }),
                document_action_tx(s, move |ui, tx| {
                    let revision = ui.document.revision();
                    let offset = {
                        let ui = &mut *ui;
                        ui.presentation
                            .search
                            .step(&ui.document.edit().text, revision, 1)
                    };
                    if let Some(offset) = offset {
                        scroll_to_match(ui, offset, dark, wrap, tx);
                    }
                }),
                document_action_tx(s, |ui, tx| ui.presentation.search.close(tx)),
            )
        });
    let key_open_search = document_action_tx(s, move |ui, tx| open_search(ui, wrap, tx));
    let key_close_search = document_action_tx(s, |ui, tx| ui.presentation.search.close(tx));
    theme::surface(dark)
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
                && s.files
                    .as_ref()
                    .is_some_and(|ui| ui.presentation.search.open)
            {
                key_close_search(s, tx);
                return true;
            }
            false
        })
        .child(theme::header(
            &target.path,
            &target.directory,
            status.as_deref(),
            actions,
            Some(close_btn),
        ))
        .children(search_bar)
        .children(error.map(|message| {
            rune::col()
                .full_width()
                .child(git_panel::note(message, "alert"))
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
                .then(|| git_panel::note(t("filesPanel.draftLimit"), "alert")),
        )
        .children(
            (ui.reader.busy() && ui.reader.preview().is_none())
                .then(|| git_panel::note(t("instanceInfo.loading"), "status")),
        )
        .child(content_view.remaining())
        .children(editor::decision(s, ui))
}

fn code_controls(
    dark: bool,
    input_scope: &std::rc::Rc<()>,
    scope: u64,
    revision: u64,
    section: usize,
    code: &theme::CodeFrame<'_>,
) -> El {
    let index = rune_theme_codenomad::markdown::code_block_index(code.index);
    let node_key = if section == 0 {
        index.to_string()
    } else {
        format!("{section}-{index}")
    };
    let wrap = theme::wrap_button(
        dark,
        t(if code.wrapped {
            "markdown.codeBlock.wrap.disable"
        } else {
            "markdown.codeBlock.wrap.enable"
        }),
        code.wrapped,
        screen::action_tx(input_scope, move |s, _| {
            if let Some(ui) = current_markdown(s, scope, revision) {
                let overrides = &mut ui.presentation.unwrapped_blocks;
                if !overrides.remove(&(section, index)) {
                    overrides.insert((section, index));
                }
            }
        }),
    )
    .key(format!("file-code-wrap-{node_key}"));
    let text = code.source.to_owned();
    let copy = theme::code_copy(
        dark,
        t("markdown.codeBlock.copy.label"),
        screen::action_tx(input_scope, move |s, tx| {
            if current_markdown(s, scope, revision).is_some() {
                crate::chat::tools::children::note_clipboard_write();
                tx.copy(text.clone());
            }
        }),
    )
    .key(format!("file-code-copy-{node_key}"));
    theme::code_header(dark, code.language.unwrap_or_default(), wrap, copy)
}
fn current_markdown(s: &mut State, scope: u64, revision: u64) -> Option<&mut super::Ui> {
    s.files.as_mut().filter(|ui| {
        !ui.stopped
            && !ui.presentation.source
            && ui.presentation.kind == Some(Kind::Text(Format::Markdown))
            && ui.document.scope() == scope
            && ui.document.revision() == revision
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
