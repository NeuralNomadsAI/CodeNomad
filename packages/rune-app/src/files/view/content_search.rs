use crate::{
    State,
    files::Ui,
    screen,
    strings::{locale, t},
};
use rune::{El, Key, Mods, TextEdit, Tx};
use rune_theme_codenomad::{
    catalogue, files_panel,
    layout::{self, Layout},
    workspace_tree::search as search_theme,
};

const SCROLL_KEY: &str = "workspace-content-search-scroll";
const INPUT_KEY: &str = "files-content-search-input";

fn format_line_count(count: usize) -> String {
    match count {
        0 => t("files.contentSearch.empty").to_owned(),
        1 => t("files.contentSearch.count.one").to_owned(),
        n => catalogue::format(
            locale(),
            "files.contentSearch.count.other",
            &[("count", &n.to_string())],
        ),
    }
}

fn open_result(s: &mut State, result_id: u64, directory: &str, index: usize, tx: &mut Tx) {
    if !super::actions::can_preview(s) {
        return;
    }
    let opened = s
        .files
        .as_mut()
        .is_some_and(|ui| ui.open_content_search_result(result_id, directory, index));
    if opened {
        super::actions::finish_open_preview(s, tx);
    }
}

fn focus_result(s: &mut State, indices: impl Iterator<Item = usize>, tx: &mut Tx) -> bool {
    if !super::actions::can_preview(s) {
        return false;
    }
    let Some(ui) = s
        .files
        .as_mut()
        .filter(|ui| ui.actions_ready() && ui.content_search.shows_results_pane())
    else {
        return false;
    };
    let Some(result) = ui.content_search.result() else {
        return false;
    };
    let Some(index) = indices
        .take_while(|&i| i < result.items.len())
        .find(|&i| !ui.tree.is_protected_git_path(&result.items[i].path))
    else {
        return false;
    };
    ui.content_search.selected = Some(index);
    let key = format!("files-content-search-result-{index}");
    tx.focus_when_shown(&key, true);
    tx.scroll_into_view_in(SCROLL_KEY, key);
    true
}

fn return_to_input(tx: &mut Tx) {
    if tx.by_keys() || tx.focus_visible() {
        tx.focus(INPUT_KEY, true);
        tx.scroll_into_view(INPUT_KEY);
    }
    tx.instant();
}

pub(super) fn bar(s: &State, ui: &Ui, touch: bool, rtl: bool) -> El {
    let scope = s.input_scope.clone();
    let edit_scope = scope.clone();
    let key_scope = scope.clone();
    let can_submit = ui.content_search.can_submit(ui.actions_ready());
    let input = layout::hinted_field(
        &ui.content_search.query,
        t("files.contentSearch.placeholder"),
    )
    .label(t("files.contentSearch.ariaLabel"))
    .input_mode(rune::InputMode::Search)
    .autofill(rune::Autofill::Off)
    .on_edit(move |s: &mut State| -> &mut TextEdit {
        if s.current_scope(&edit_scope)
            && let Some(ui) = &mut s.files
            && !ui.stopped
        {
            return &mut ui.content_search.query;
        }
        *s.rejected_edit = TextEdit::new("");
        &mut s.rejected_edit
    })
    .on_change(screen::action_tx(&scope, |s, tx| {
        if let Some(ui) = &mut s.files
            && ui.content_search.on_query_changed()
        {
            tx.instant();
        }
    }))
    .on_submit(screen::action_tx(&scope, |s, tx| {
        if let Some(ui) = &mut s.files
            && ui.submit_content_search()
        {
            tx.instant();
        }
    }))
    .on_key(move |s: &mut State, event, tx| {
        if !s.current_scope(&key_scope) || event.mods != Mods::default() {
            return false;
        }
        if event.key == Key::Down {
            return focus_result(s, 0.., tx);
        }
        let Some(ui) = &mut s.files else {
            return false;
        };
        match event.key {
            Key::Escape => {
                if tx.key_repeat() {
                    return true;
                }
                if ui.content_search.busy() {
                    ui.cancel_content_search();
                    tx.instant();
                    true
                } else if ui.content_search.shows_results_pane() {
                    ui.content_search.show_files();
                    tx.instant();
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    });

    search_theme::bar(
        input,
        search_theme::BarSpec {
            aria_label: t("files.contentSearch.ariaLabel"),
            clear_visible: ui.content_search.has_clearable_state() && !ui.stopped,
            clear_label: t("files.contentSearch.clear"),
            case_sensitive: ui.content_search.case_sensitive,
            case_label: t("files.contentSearch.caseSensitive"),
            case_disabled: ui.stopped,
            submit_label: t("files.contentSearch.submit"),
            submit_disabled: !can_submit,
            divider: ui.content_search.shows_results_pane()
                || ui.content_search.has_saved_results()
                || ui.content_search.validation_error().is_some(),
            touch,
            rtl,
        },
        screen::action_tx(&scope, |s, tx| {
            if let Some(ui) = &mut s.files {
                ui.clear_content_search();
            }
            tx.focus(INPUT_KEY, tx.focus_visible() || tx.by_keys());
            tx.instant();
        }),
        screen::action_tx(&scope, |s, tx| {
            if let Some(ui) = &mut s.files
                && !ui.stopped
            {
                ui.content_search.toggle_case_sensitive();
                tx.instant();
            }
        }),
        screen::action_tx(&scope, |s, tx| {
            if let Some(ui) = &mut s.files
                && ui.submit_content_search()
            {
                tx.instant();
            }
        }),
    )
}

pub(super) fn validation_error(ui: &Ui, rtl: bool) -> Option<El> {
    let error = ui.content_search.validation_error()?;
    Some(search_theme::validation_error(t(error.message_key()), rtl))
}

pub(super) fn saved_results_bar(s: &State, ui: &Ui, touch: bool, rtl: bool) -> Option<El> {
    let result = ui.content_search.result()?;
    let count_label = format_line_count(result.items.len());
    let scope = s.input_scope.clone();
    Some(search_theme::saved_results_bar(
        &count_label,
        t("files.contentSearch.showResults"),
        touch,
        rtl,
        screen::action_tx(&scope, |s, tx| {
            if let Some(ui) = &mut s.files {
                ui.tree_scroll.retain_for_remount();
                ui.content_search.show_results();
                return_to_input(tx);
            }
        }),
    ))
}

pub(super) fn results_pane(s: &State, ui: &Ui, touch: bool, rtl: bool) -> El {
    let scope = s.input_scope.clone();
    let header = if ui.content_search.busy() {
        search_theme::loading_bar(
            t("files.contentSearch.searching"),
            t("files.contentSearch.cancel"),
            touch,
            rtl,
            screen::action_tx(&scope, |s, tx| {
                if let Some(ui) = &mut s.files {
                    ui.cancel_content_search();
                }
                tx.focus(INPUT_KEY, tx.focus_visible() || tx.by_keys());
                tx.instant();
            }),
        )
    } else {
        let count_label = ui
            .content_search
            .result()
            .map(|result| format_line_count(result.items.len()));
        search_theme::summary_bar(
            count_label.as_deref(),
            t("files.contentSearch.backToFiles"),
            touch,
            rtl,
            screen::action_tx(&scope, |s, tx| {
                if let Some(ui) = &mut s.files {
                    ui.content_search.show_files();
                    return_to_input(tx);
                }
            }),
        )
    };

    let mut body = rune::col().full_width();
    if let Some(error) = ui.content_search.error()
        && !ui.content_search.busy()
    {
        let retry_label = error.is_retryable().then(|| t("files.contentSearch.retry"));
        let retry_disabled = !ui.content_search.can_submit(ui.actions_ready());
        body = body.child(search_theme::error_block(
            t(error.message_key()),
            retry_label,
            retry_disabled,
            touch,
            rtl,
            screen::action_tx(&scope, |s, tx| {
                if let Some(ui) = &mut s.files
                    && ui.submit_content_search()
                {
                    return_to_input(tx);
                }
            }),
        ));
    } else if let Some(settled) = ui.content_search.settled() {
        if settled.result.truncated {
            body = body.child(search_theme::truncated_note(
                t("files.contentSearch.truncated"),
                rtl,
            ));
        }
        if !settled.result.items.is_empty() {
            let result_id = settled.id;
            let directory = settled.directory.clone();
            let total = settled.result.items.len();
            let preview_allowed = ui.actions_ready() && super::actions::can_preview(s);
            let active_locale = locale();
            let rows: Vec<El> = settled
                .result
                .items
                .iter()
                .enumerate()
                .map(|(index, item)| {
                    let row_key = format!("files-content-search-result-{index}");
                    let line_text = item.line.to_string();
                    let aria_label = catalogue::format(
                        active_locale,
                        "files.contentSearch.resultAriaLabel",
                        &[
                            ("path", item.path.as_str()),
                            ("line", line_text.as_str()),
                            ("text", item.text.as_str()),
                        ],
                    );
                    let disabled = !preview_allowed || ui.tree.is_protected_git_path(&item.path);
                    let press_dir = directory.clone();
                    let key_dir = directory.clone();
                    let key_scope = scope.clone();
                    search_theme::result_row(
                        row_key,
                        search_theme::ResultRow {
                            path: &item.path,
                            line: item.line,
                            text: &item.text,
                            submatches: &item.submatches,
                            aria_label: &aria_label,
                            selected: ui.content_search.selected == Some(index),
                            disabled,
                            touch,
                            rtl,
                        },
                        screen::action_tx(&scope, move |s, tx| {
                            open_result(s, result_id, &press_dir, index, tx);
                        }),
                    )
                    .on_key(move |s: &mut State, event, tx| {
                        if !s.current_scope(&key_scope) || event.mods != Mods::default() {
                            return false;
                        }
                        match &event.key {
                            Key::Enter => {
                                if !disabled && !tx.key_repeat() {
                                    open_result(s, result_id, &key_dir, index, tx);
                                }
                                true
                            }
                            Key::Text(ch) if ch == " " => {
                                if !disabled && !tx.key_repeat() {
                                    open_result(s, result_id, &key_dir, index, tx);
                                }
                                true
                            }
                            Key::Down => {
                                focus_result(s, index + 1..total, tx);
                                true
                            }
                            Key::Up => {
                                if !focus_result(s, (0..index).rev(), tx) {
                                    tx.focus(INPUT_KEY, true);
                                    tx.scroll_into_view(INPUT_KEY);
                                }
                                true
                            }
                            Key::Home => focus_result(s, 0..total, tx),
                            Key::End => focus_result(s, (0..total).rev(), tx),
                            Key::Escape => {
                                tx.focus(INPUT_KEY, true);
                                tx.scroll_into_view(INPUT_KEY);
                                true
                            }
                            _ => false,
                        }
                    })
                })
                .collect();
            body = body.child(search_theme::results_list(
                rows,
                t("files.contentSearch.resultsAriaLabel"),
                rtl,
            ));
        }
    }

    files_panel::pane_column().child(header).child(
        files_panel::saved_scroll::<State>(SCROLL_KEY, &ui.content_search.scroll)
            .child(body)
            .hover_scrollbar(),
    )
}
