use super::{
    CANCEL_BUTTON, DIALOG_KEY, GO_BUTTON, HOME_BUTTON, LIST_KEY, NEW_FOLDER_ACTIONS,
    NEW_FOLDER_BUTTON, NEW_FOLDER_CANCEL, NEW_FOLDER_CONFIRM, NEW_FOLDER_ERROR, NEW_FOLDER_INPUT,
    NEW_FOLDER_PANEL, OPEN_BUTTON, PARENT_BUTTON, PATH_FIELD, RETRY_BUTTON, RowSelection, UP_ROW,
    actions::{
        cancel_create_folder, close, confirm_current, navigate, open_create_folder, retry,
        submit_create_folder, submit_path_input,
    },
    blocked_by_higher_modal, folder_row_key, handle_key, is_open,
};
use crate::{
    State, screen,
    strings::{locale, t, with_locale},
};
use rune::{El, col};
use rune_theme_codenomad::{
    Space, form_controls,
    layout::{self, Layout},
    section_header::{self, HeaderScale},
    shell::directory_browser as browser_theme,
    window_frame::{ModalWidth, mount_sized_dialog},
};

pub(super) const PATH_AUTOFILL: rune::Autofill = rune::Autofill::Off;

pub(crate) fn append_overlay(s: &State, cx: &rune::Cx<State>, layer: &mut Vec<El>) {
    if !is_open(s) || blocked_by_higher_modal(s) {
        return;
    }
    let browser = &s.shell.directory_browser;
    let scope = browser
        .scope
        .clone()
        .unwrap_or_else(|| s.input_scope.clone());
    let render_locale = locale();
    let loading = browser.is_loading();
    let creating = browser.is_creating();
    let busy = loading || creating;
    let title = t("directoryBrowser.goTo");

    let active_descendant = browser.selected.as_ref().map(|sel| match sel {
        RowSelection::Parent => UP_ROW.to_owned(),
        RowSelection::Folder(index) => folder_row_key(*index),
    });

    let path_input = layout::hinted_field(
        &browser.path_input,
        t("directoryBrowser.currentFolder.inputPlaceholder"),
    )
    .label(t("directoryBrowser.currentFolder.inputAriaLabel"))
    .autofill(PATH_AUTOFILL)
    .active_descendant(active_descendant)
    .on_edit({
        let scope = scope.clone();
        move |s: &mut State| {
            if s.current_scope(&scope) {
                &mut s.shell.directory_browser.path_input
            } else {
                &mut s.rejected_edit
            }
        }
    })
    .on_change(screen::action_tx(&scope, |s, _| {
        s.shell.directory_browser.selected = None;
        s.shell.directory_browser.ignore_pointer_hover = true;
    }))
    .on_submit({
        let scope = scope.clone();
        move |s: &mut State, tx| {
            if s.current_scope(&scope) {
                with_locale(render_locale, || submit_path_input(s, tx));
            }
        }
    })
    .on_key({
        let scope = scope.clone();
        move |s: &mut State, event, tx| {
            s.current_scope(&scope) && with_locale(render_locale, || handle_key(s, event, tx))
        }
    });
    let address_row = browser_theme::address_row(
        path_input,
        PATH_FIELD,
        GO_BUTTON,
        t("directoryBrowser.goToTypedPath"),
        busy || browser.path_input.text.trim().is_empty(),
        screen::action_tx(&scope, move |s, tx| {
            with_locale(render_locale, || submit_path_input(s, tx));
        }),
    );

    let parent_target = browser.parent_path.clone();
    let home_target = browser.home_path.clone();
    let home_disabled = busy
        || home_target.is_none()
        || home_target.as_deref() == Some(browser.current_path.as_str());

    let mut toolbar_leading = vec![
        layout::button_tx(
            t("directoryBrowser.goToParent"),
            busy || parent_target.is_none(),
            screen::action_tx(&scope, move |s, tx| {
                if let Some(parent) = parent_target.clone() {
                    navigate(s, Some(parent), tx);
                }
            }),
        )
        .key(PARENT_BUTTON),
    ];
    if let Some(home) = home_target {
        toolbar_leading.push(
            layout::button_tx(
                t("directoryBrowser.goToHome"),
                home_disabled,
                screen::action_tx(&scope, move |s, tx| {
                    navigate(s, Some(home.clone()), tx);
                }),
            )
            .key(HOME_BUTTON),
        );
    }
    let new_folder_btn = layout::button_tx(
        if creating {
            t("directoryBrowser.creating")
        } else {
            t("directoryBrowser.newFolder")
        },
        !browser.can_create_folder() || browser.create_open,
        screen::action_tx(&scope, move |s, tx| {
            with_locale(render_locale, || open_create_folder(s, tx));
        }),
    )
    .key(NEW_FOLDER_BUTTON);
    let nav_toolbar = browser_theme::toolbar(toolbar_leading, Some(new_folder_btn));

    let create_panel = browser.create_open.then(|| {
        let name_field = form_controls::build_text_input(
            layout::hinted_field(
                &browser.create_name,
                t("directoryBrowser.createFolder.inputPlaceholder"),
            )
            .label(t("directoryBrowser.createFolder.inputLabel"))
            .autofill(PATH_AUTOFILL)
            .read_only(creating)
            .on_edit({
                let scope = scope.clone();
                move |s: &mut State| {
                    if s.current_scope(&scope) {
                        &mut s.shell.directory_browser.create_name
                    } else {
                        &mut s.rejected_edit
                    }
                }
            })
            .on_change(screen::action_tx(&scope, |s, _| {
                s.shell.directory_browser.create_error = None;
            }))
            .on_submit({
                let scope = scope.clone();
                move |s: &mut State, tx| {
                    if s.current_scope(&scope) {
                        with_locale(render_locale, || submit_create_folder(s, tx));
                    }
                }
            })
            .on_key({
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            }),
        )
        .key(NEW_FOLDER_INPUT)
        .literal_direction();

        let mut panel = rune_theme_codenomad::card::Card::inset()
            .key(NEW_FOLDER_PANEL)
            .role("region")
            .label(t("directoryBrowser.createFolder.title"))
            .child(section_header::heading(
                t("directoryBrowser.createFolder.title"),
                HeaderScale::Service,
            ))
            .child(name_field);
        if let Some(err) = &browser.create_error {
            panel = panel.child(
                rune_theme_codenomad::feedback::inline_error(err.as_str()).key(NEW_FOLDER_ERROR),
            );
        }
        panel
            .child(
                rune_theme_codenomad::button::confirm_footer(
                    layout::button_tx(
                        t("directoryBrowser.createFolder.cancelLabel"),
                        creating,
                        screen::action_tx(&scope, move |s, tx| {
                            with_locale(render_locale, || cancel_create_folder(s, tx));
                        }),
                    )
                    .key(NEW_FOLDER_CANCEL),
                    layout::primary_button_tx(
                        if creating {
                            t("directoryBrowser.creating")
                        } else {
                            t("directoryBrowser.createFolder.confirmLabel")
                        },
                        creating || browser.create_name.text.trim().is_empty(),
                        screen::action_tx(&scope, move |s, tx| {
                            with_locale(render_locale, || submit_create_folder(s, tx));
                        }),
                    )
                    .key(NEW_FOLDER_CONFIRM),
                )
                .key(NEW_FOLDER_ACTIONS),
            )
            .build()
    });

    let mut rows: Vec<El> = Vec::new();
    if browser.error.is_some() {
        rows.push(rune_theme_codenomad::feedback::retry_block(
            t("directoryBrowser.load.errorFallback"),
            None,
            Some(
                layout::button_tx(
                    t("sessionList.loadError.retry"),
                    loading,
                    screen::action_tx(&scope, move |s, tx| {
                        with_locale(render_locale, || retry(s, tx));
                    }),
                )
                .key(RETRY_BUTTON),
            ),
        ));
    } else if loading && browser.folders.is_empty() && browser.parent_path.is_none() {
        rows.push(
            rune_theme_codenomad::feedback::EmptyState::row(t("directoryBrowser.loadingFolders"))
                .centered()
                .build(),
        );
    } else {
        if let Some(parent) = browser.parent_path.clone() {
            let hover_scope = scope.clone();
            let press_scope = scope.clone();
            let move_scope = scope.clone();
            let mut up_row = browser_theme::folder_row(
                UP_ROW.to_owned(),
                &browser_theme::ARROW_UP,
                "..",
                Some(t("directoryBrowser.upOneLevel")),
                false,
                browser.selected == Some(RowSelection::Parent),
                busy,
                move |s: &mut State, hovered, _| {
                    if hovered
                        && s.current_scope(&hover_scope)
                        && !s.shell.directory_browser.ignore_pointer_hover
                    {
                        s.shell.directory_browser.selected = Some(RowSelection::Parent);
                    }
                },
                move |s: &mut State, tx| {
                    if s.current_scope(&press_scope) {
                        with_locale(render_locale, || navigate(s, Some(parent.clone()), tx));
                    }
                },
            );
            if !busy {
                up_row = up_row.on_pointer_move(move |s: &mut State, p| {
                    if !s.current_scope(&move_scope) {
                        return;
                    }
                    let pos = (p.x, p.y);
                    if s.shell.directory_browser.last_pointer_pos != Some(pos) {
                        s.shell.directory_browser.last_pointer_pos = Some(pos);
                        s.shell.directory_browser.ignore_pointer_hover = false;
                        s.shell.directory_browser.selected = Some(RowSelection::Parent);
                    }
                });
            }
            rows.push(up_row);
        }
        if browser.folders.is_empty() {
            rows.push(
                rune_theme_codenomad::feedback::EmptyState::row(t("directoryBrowser.noFolders"))
                    .centered()
                    .build(),
            );
        } else {
            for (index, folder) in browser.folders.iter().enumerate() {
                let path = folder.path.clone();
                let hover_scope = scope.clone();
                let press_scope = scope.clone();
                let move_scope = scope.clone();
                let mut row_el = browser_theme::folder_row(
                    folder_row_key(index),
                    &browser_theme::FOLDER,
                    &folder.name,
                    None,
                    true,
                    browser.selected == Some(RowSelection::Folder(index)),
                    busy,
                    move |s: &mut State, hovered, _| {
                        if hovered
                            && s.current_scope(&hover_scope)
                            && !s.shell.directory_browser.ignore_pointer_hover
                        {
                            s.shell.directory_browser.selected = Some(RowSelection::Folder(index));
                        }
                    },
                    move |s: &mut State, tx| {
                        if s.current_scope(&press_scope) {
                            with_locale(render_locale, || navigate(s, Some(path.clone()), tx));
                        }
                    },
                );
                if !busy {
                    row_el = row_el.on_pointer_move(move |s: &mut State, p| {
                        if !s.current_scope(&move_scope) {
                            return;
                        }
                        let pos = (p.x, p.y);
                        if s.shell.directory_browser.last_pointer_pos != Some(pos) {
                            s.shell.directory_browser.last_pointer_pos = Some(pos);
                            s.shell.directory_browser.ignore_pointer_hover = false;
                            s.shell.directory_browser.selected = Some(RowSelection::Folder(index));
                        }
                    });
                }
                rows.push(row_el);
            }
        }
    }

    let viewport = if browser.viewport.0 > 0.0 && browser.viewport.1 > 0.0 {
        browser.viewport
    } else {
        layout::viewport_size()
    };
    let modal_width = ModalWidth::Browser.clamp(viewport.0);
    let anchor = browser
        .anchor
        .as_deref()
        .and_then(|key| layout::window_layout(cx, key).map(|rect| (key, rect)));
    let height = anchor.map_or(viewport.1, |(_, [_, y, _, h])| {
        browser_theme::popup_height(viewport.1, y, h)
    });
    let list = browser_theme::list(title, height, create_panel.is_some(), rows).key(LIST_KEY);
    let can_confirm = !busy && browser.effective_target_path().is_some();
    let footer = rune_theme_codenomad::button::confirm_footer(
        layout::button_tx(
            t("directoryBrowser.close"),
            false,
            screen::action_tx(&scope, close),
        )
        .key(CANCEL_BUTTON),
        layout::primary_button_tx(
            t("directoryBrowser.openCurrent"),
            !can_confirm,
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || confirm_current(s, tx));
            }),
        )
        .key(OPEN_BUTTON),
    );

    let key_scope = scope.clone();
    let body = col()
        .full_width()
        .pad(Space::Md)
        .separate(Space::Sm)
        .on_key(move |s: &mut State, event, tx| {
            s.current_scope(&key_scope) && with_locale(render_locale, || handle_key(s, event, tx))
        })
        .child(address_row)
        .child(nav_toolbar)
        .children(create_panel)
        .child(list)
        .child(footer);

    if let Some((key, _)) = anchor {
        layer.push(browser_theme::popup(
            key,
            DIALOG_KEY,
            title,
            body,
            modal_width,
            height,
            screen::action_tx(&scope, |s, _| {
                s.shell.directory_browser.dismiss_from_dialog();
                (s.wake)();
            }),
        ));
        return;
    }
    let close_scope = scope.clone();
    let dialog_key_scope = scope.clone();
    mount_sized_dialog(
        layout::dialog(
            DIALOG_KEY,
            title,
            t("directoryBrowser.close"),
            move |s: &mut State| {
                if s.current_scope(&close_scope) {
                    s.shell.directory_browser.dismiss_from_dialog();
                    (s.wake)();
                }
            },
        )
        .open(true)
        .click_outside(true)
        // Keys from the header or the panel itself miss the body handler; Escape there must not
        // dismiss the browser while the new-folder prompt is open.
        .on_key(move |s: &mut State, event, tx| {
            s.current_scope(&dialog_key_scope)
                && with_locale(render_locale, || handle_key(s, event, tx))
        })
        .child(body),
        ModalWidth::Browser,
        viewport.0,
        layer,
    );
}
