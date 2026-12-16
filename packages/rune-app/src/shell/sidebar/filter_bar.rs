use super::projection::{VisibleRow, WorktreeOption};
use crate::{
    State,
    launcher::{self, search::Search},
    screen::{self, Editor},
    shell::session_actions::{self, ArchiveFilter, SessionSort},
    strings::t,
};
use rune::{El, KeyEvent, Tx};
use rune_theme_codenomad::{
    catalogue,
    layout::hinted_field,
    primitives,
    search_field::SearchField,
    shell::notices::sidebar::{self as theme, SelectAllState},
};
use std::{collections::HashSet, rc::Rc};

#[allow(clippy::too_many_arguments)]
pub(super) fn filter_bar(
    s: &State,
    l: &launcher::Launcher,
    scope: &Rc<()>,
    width: f32,
    render_locale: &'static str,
    rows: &[VisibleRow],
    hidden_match_count: usize,
    active_sort: SessionSort,
    active_archive_filter: ArchiveFilter,
    active_include_main: bool,
    active_include_sub: bool,
    active_favorites_only: bool,
    worktree_options: &[WorktreeOption],
    active_worktree_filter: Option<&WorktreeOption>,
    editor_keys: impl Fn(&mut State, &KeyEvent, &mut Tx) -> bool + 'static,
    filter_overlays: &mut Vec<El>,
) -> El {
    let name = t("sessionList.filter.ariaLabel");
    let mut all_selectable_ids = Vec::new();
    let mut seen_selectable = HashSet::new();
    for entry in rows.iter() {
        if seen_selectable.insert(entry.id.clone()) {
            all_selectable_ids.push(entry.id.clone());
        }
        for (desc, _) in &entry.descendants {
            if seen_selectable.insert(desc.clone()) {
                all_selectable_ids.push(desc.clone());
            }
        }
    }
    let selected_visible_ids: Vec<String> = all_selectable_ids
        .iter()
        .filter(|id| session_actions::is_selected(s, id))
        .cloned()
        .collect();
    let select_all_state = if selected_visible_ids.is_empty() {
        SelectAllState::None
    } else if selected_visible_ids.len() == all_selectable_ids.len() {
        SelectAllState::All
    } else {
        SelectAllState::Partial
    };
    let toggle_all_ids = all_selectable_ids.clone();
    let select_all_btn = theme::select_all_button(
        "session-select-all",
        select_all_state,
        all_selectable_ids.is_empty(),
        t("sessionList.selection.selectAllAriaLabel"),
        t("sessionList.selection.selectAllLabel"),
        screen::action_tx(scope, move |s, tx| {
            session_actions::toggle_select_all(s, toggle_all_ids.clone(), tx)
        }),
    );
    let search_row = SearchField::boxed(
        hinted_field(&l.search, t("sessionList.filter.placeholder"))
            .label(name)
            .input_mode(rune::InputMode::Search)
            .autofill(rune::Autofill::Off)
            .on_edit(screen::edit(scope, Editor::Search))
            .on_key(editor_keys),
        "session-search",
    )
    .clear_button(
        !l.search.text.is_empty(),
        t("sessionList.status.clear"),
        screen::action_tx(scope, |s, tx| {
            if let Some(l) = s.screen.launcher_mut() {
                l.search = rune::edit::TextEdit::new("");
            }
            tx.focus("session-search", tx.focus_visible());
            tx.instant();
        }),
    )
    .filter_toggle(select_all_btn)
    .build();
    let (pair_w, pair_menu_w) = theme::filter_select_pair_widths(width);
    let sort_activity_label = t("sessionList.sort.activity").to_owned();
    let sort_name_label = t("sessionList.sort.name").to_owned();
    let sort_worktree_label = t("sessionList.sort.worktree").to_owned();
    let current_sort_label = match active_sort {
        SessionSort::Activity => sort_activity_label.as_str(),
        SessionSort::Name => sort_name_label.as_str(),
        SessionSort::Worktree => sort_worktree_label.as_str(),
    };
    let sort_labels = vec![
        sort_activity_label.clone(),
        sort_name_label.clone(),
        sort_worktree_label.clone(),
    ];
    let choose_sort_name = sort_name_label.clone();
    let choose_sort_worktree = sort_worktree_label.clone();
    let sort_scope = scope.clone();
    let sort_select = theme::filter_select(
        "session-sort-filter",
        &sort_labels,
        Some(current_sort_label),
        t("sessionList.sort.ariaLabel"),
        pair_w,
        pair_menu_w,
        session_actions::sort_open(s),
        screen::action(scope, session_actions::toggle_sort_open),
        screen::action(scope, session_actions::close_sort),
        move |s: &mut State, picked: &str, tx: &mut Tx| {
            if !s.current_scope(&sort_scope) {
                return;
            }
            let next = if picked == choose_sort_name {
                SessionSort::Name
            } else if picked == choose_sort_worktree {
                SessionSort::Worktree
            } else {
                SessionSort::Activity
            };
            session_actions::set_sort_by(s, next, tx);
        },
        filter_overlays,
    );
    let all_worktrees_label = t("sessionList.worktreeFilter.all").to_owned();
    let mut worktree_labels = Vec::with_capacity(1 + worktree_options.len());
    worktree_labels.push(all_worktrees_label.clone());
    let mut worktree_choices = Vec::with_capacity(worktree_options.len());
    for opt in worktree_options {
        worktree_labels.push(opt.label.clone());
        worktree_choices.push((opt.label.clone(), opt.value.clone()));
    }
    let current_worktree_label = active_worktree_filter
        .map(|opt| opt.label.as_str())
        .unwrap_or(all_worktrees_label.as_str());
    let wt_scope = scope.clone();
    let worktree_select = theme::filter_select(
        "session-worktree-filter",
        &worktree_labels,
        Some(current_worktree_label),
        t("sessionList.worktreeFilter.ariaLabel"),
        pair_w,
        pair_menu_w,
        session_actions::worktree_filter_open(s),
        screen::action(scope, session_actions::toggle_worktree_filter_open),
        screen::action(scope, session_actions::close_worktree_filter),
        move |s: &mut State, picked: &str, tx: &mut Tx| {
            if !s.current_scope(&wt_scope) {
                return;
            }
            let next = worktree_choices
                .iter()
                .find(|(label, _)| label == picked)
                .map(|(_, value)| value.clone())
                .unwrap_or_default();
            session_actions::set_worktree_filter(s, next, tx);
        },
        filter_overlays,
    );
    let active_label = t("sessionList.archiveFilter.active").to_owned();
    let archived_label = t("sessionList.archiveFilter.archived").to_owned();
    let all_label = t("sessionList.archiveFilter.all").to_owned();
    let current_archive_label = match active_archive_filter {
        ArchiveFilter::Active => active_label.as_str(),
        ArchiveFilter::Archived => archived_label.as_str(),
        ArchiveFilter::All => all_label.as_str(),
    };
    let archive_labels = vec![
        active_label.clone(),
        archived_label.clone(),
        all_label.clone(),
    ];
    let choose_active = active_label.clone();
    let choose_archived = archived_label.clone();
    let choose_scope = scope.clone();
    let archive_select = theme::archive_filter_select(
        &archive_labels,
        Some(current_archive_label),
        t("sessionList.archiveFilter.ariaLabel"),
        width,
        session_actions::archive_filter_open(s),
        screen::action(scope, session_actions::toggle_archive_filter_open),
        screen::action(scope, session_actions::close_archive_filter),
        move |s: &mut State, picked: &str, tx: &mut Tx| {
            if !s.current_scope(&choose_scope) {
                return;
            }
            let next = if picked == choose_archived {
                ArchiveFilter::Archived
            } else if picked == choose_active {
                ArchiveFilter::Active
            } else {
                ArchiveFilter::All
            };
            session_actions::set_archive_filter(s, next, tx);
        },
        filter_overlays,
    );
    let main_checkbox = rune_theme_codenomad::selection_controls::Checkbox::compact(
        t("sessionList.filter.includeMainSessions"),
        active_include_main,
    )
    .on_toggle_tx(screen::action_tx(
        scope,
        session_actions::toggle_include_main_sessions,
    ))
    .build()
    .key("session-filter-main");
    let subsessions_checkbox = rune_theme_codenomad::selection_controls::Checkbox::compact(
        t("sessionList.filter.includeSubsessions"),
        active_include_sub,
    )
    .on_toggle_tx(screen::action_tx(
        scope,
        session_actions::toggle_include_subsessions,
    ))
    .build()
    .key("session-filter-subsessions");
    let favorites_toggle = theme::filter_favorites_toggle(
        "session-filter-favorites-only",
        t("sessionList.favorite.only"),
        active_favorites_only,
        screen::action_tx(scope, session_actions::toggle_favorites_only),
    );
    let reset_btn = theme::filter_reset_button(
        t("sessionList.filter.reset"),
        screen::action_tx(scope, |s, tx| {
            if let Some(l) = s.screen.launcher_mut() {
                l.search = rune::edit::TextEdit::new("");
            }
            session_actions::reset_filter_bar(s);
            tx.instant();
        }),
    );
    let show_hidden_btn = (hidden_match_count > 0).then(|| {
        let count_text = hidden_match_count.to_string();
        let label = catalogue::format(
            render_locale,
            if hidden_match_count == 1 {
                "sessionList.filter.showHidden.one"
            } else {
                "sessionList.filter.showHidden.other"
            },
            &[("count", &count_text)],
        );
        theme::filter_show_hidden_button(
            &label,
            screen::action_tx(scope, |s, tx| {
                tx.focus("session-search", false);
                session_actions::show_hidden_matches(s, tx);
            }),
        )
    });
    let bulk_bar = (!selected_visible_ids.is_empty()).then(|| {
        let selected_count = selected_visible_ids.len();
        let count_text = selected_count.to_string();
        let delete_label = catalogue::format(
            render_locale,
            "sessionList.bulkDelete.button",
            &[("count", &count_text)],
        );
        let delete_aria = catalogue::format(
            render_locale,
            if selected_count == 1 {
                "sessionList.bulkDelete.ariaLabel.one"
            } else {
                "sessionList.bulkDelete.ariaLabel.other"
            },
            &[("count", &count_text)],
        );
        let delete_disabled = !Search::confirmed(s, l)
            || selected_visible_ids
                .iter()
                .all(|id| session_actions::delete_disabled(s, id));
        let bulk_ids = selected_visible_ids;
        theme::bulk_selection_bar(
            &delete_label,
            &delete_aria,
            t("sessionList.selection.clearLabel"),
            t("sessionList.selection.clearAriaLabel"),
            delete_disabled,
            screen::action_tx(scope, move |s, tx| {
                session_actions::request_bulk_delete(
                    s,
                    bulk_ids.clone(),
                    Some("session-select-all".into()),
                    tx,
                )
            }),
            screen::action_tx(scope, session_actions::clear_selection),
        )
    });
    primitives::panel_band()
        .key("session-search-bar")
        .role("group")
        .label(name)
        .child(search_row)
        .child(theme::filter_select_row(sort_select, worktree_select))
        .child(archive_select)
        .child(theme::filter_scope_row(main_checkbox, subsessions_checkbox))
        .child(theme::filter_footer_row(favorites_toggle, reset_btn))
        .children(show_hidden_btn)
        .children(bulk_bar)
}
