use super::{
    filter_bar::filter_bar,
    menu::{RowLabels, build_session_menu, session_menu_state},
    projection::{visible_rows_with_options, worktree_filter_options, worktree_matches_dir},
    rows::session_list_items,
};
use crate::{
    State,
    launcher::{self, search::Search},
    screen::{self, Editor},
    shell::session_actions::{self, ArchiveFilter, SessionSort},
    strings::{locale, t},
    workspace,
};
use rune::{El, ScrollSpec, col};
use rune_theme_codenomad::{
    Space, action_menu, feedback, form_controls,
    layout::{self, Layout, hinted_field},
    primitives,
    shell::{
        self,
        icons::{BACK, FORWARD, PLUS_SQUARE},
        notices::sidebar as theme,
    },
};
use std::rc::Rc;

pub fn view(
    s: &State,
    width: f32,
    touch: bool,
    rtl: bool,
    floating: bool,
    filter_overlays: &mut Vec<El>,
) -> El {
    let Some(l) = s.screen.launcher() else {
        return col();
    };
    let scope = &s.input_scope;
    let editor_keys = {
        let scope = scope.clone();
        move |s: &mut State, key: &rune::KeyEvent, tx: &mut rune::Tx| {
            s.current_scope(&scope)
                && matches!(key.key, rune::Key::Escape | rune::Key::Function(6))
                && crate::shell::panel_keys(s, key, tx)
        }
    };
    let navigation_blocked = !launcher::can_change_session(s);
    let disabled = l.pending || navigation_blocked;
    let title = t("sessionList.header.title");
    let visit = |back| {
        let (key, help) = if back {
            ("sessionList.history.back", "sessionList.history.backTitle")
        } else {
            (
                "sessionList.history.forward",
                "sessionList.history.forwardTitle",
            )
        };
        let available = !navigation_blocked && launcher::can_visit(s, back);
        let visit_scope = scope.clone();
        rune_theme_codenomad::icon_button::IconButton::action(
            if back != rtl { &BACK } else { &FORWARD },
            t(key),
        )
        .profile(rune_theme_codenomad::icon_button::IconButtonProfile::Header { touch })
        .help(t(help))
        .disabled(!available)
        .key(key)
        .activate_on_space(false)
        .on_press_tx(move |s: &mut State, _| {
            if available && s.current_scope(&visit_scope) {
                launcher::visit(s, back);
            }
        })
        .build()
    };
    let header = shell::header(
        true,
        floating,
        touch,
        [
            visit(true),
            visit(false),
            shell::spacer(),
            theme::title(title),
            shell::spacer(),
            rune_theme_codenomad::icon_button::IconButton::action(
                &PLUS_SQUARE,
                t("sessionList.actions.newSession.ariaLabel"),
            )
            .profile(rune_theme_codenomad::icon_button::IconButtonProfile::Header { touch })
            .help(crate::settings::with_shortcut_label_excluding(
                s,
                t("sessionList.actions.newSession.title"),
                "session-new",
                if crate::timeline::search::available(s) {
                    &["session-search"]
                } else {
                    &[]
                },
            ))
            .disabled(disabled || l.creation_uncertain || crate::git::placement_unconfirmed(s))
            .key("session-new")
            .on_press_tx(screen::action_tx(scope, |s, _| {
                launcher::create_blank(s);
            }))
            .build(),
            theme::search_toggle(
                t("sessionList.filter.ariaLabel"),
                t("sessionList.filter.open"),
                l.show_search,
                touch,
                screen::action(scope, |s| {
                    if let Some(l) = s.screen.launcher_mut() {
                        l.show_search = !l.show_search;
                    }
                    if s.screen.launcher().is_none_or(|l| !l.show_search) {
                        session_actions::close_filter_bar(s);
                    }
                }),
            )
            .key("session-search-toggle"),
        ],
    );
    let searching = l.show_search && !l.search.text.trim().is_empty();
    let active_archive_filter = if l.show_search {
        session_actions::archive_filter(s)
    } else {
        ArchiveFilter::Active
    };
    let active_sort = session_actions::sort_by(s);
    let active_include_main = !l.show_search || session_actions::include_main_sessions(s);
    let active_include_sub = l.show_search && session_actions::include_subsessions(s);
    let active_favorites_only = l.show_search && session_actions::favorites_only(s);
    let worktree_options = if l.show_search || active_sort == SessionSort::Worktree {
        worktree_filter_options(s)
    } else {
        Vec::new()
    };
    let active_worktree_filter = if l.show_search {
        let raw = session_actions::worktree_filter(s);
        (!raw.is_empty())
            .then(|| {
                worktree_options.iter().find(|opt| {
                    codenomad_client::same_server_path(&opt.value, raw)
                        || worktree_matches_dir(opt, raw)
                })
            })
            .flatten()
    } else {
        None
    };
    let (rows, hidden_match_count) = visible_rows_with_options(s, l, &worktree_options);
    let count = rows.len();
    let render_locale = locale();
    let search = l.show_search.then(|| {
        filter_bar(
            s,
            l,
            scope,
            width,
            render_locale,
            &rows,
            hidden_match_count,
            active_sort,
            active_archive_filter,
            active_include_main,
            active_include_sub,
            active_favorites_only,
            &worktree_options,
            active_worktree_filter,
            editor_keys.clone(),
            filter_overlays,
        )
    });
    let compact_actions = touch || floating;
    let menu_viewport = s.shell.width().max(s.window_size[0]);
    // Resolve localized labels before entering `session_rows`: its deferred row builder runs
    // during layout after `strings::with_locale` restores the thread-local locale.
    let labels = Rc::new(RowLabels::resolve());
    let any_clearable = workspace::active_has_clearable_badges(s);
    let any_has_children = rows.iter().any(|r| r.has_children);
    let items = session_list_items(
        rows.clone(),
        labels.clone(),
        title,
        render_locale,
        width,
        touch,
        rtl,
        compact_actions,
        disabled,
        navigation_blocked,
        menu_viewport,
        any_clearable,
    );
    let mut items = col().full_width().child(items);
    let filter_empty_state = searching
        || (l.show_search
            && (active_archive_filter != ArchiveFilter::Active
                || active_worktree_filter.is_some()
                || !active_include_main
                || active_include_sub
                || active_favorites_only));
    let search_failed = Search::failed(s, l);
    let search_pending = Search::pending(s, l);
    let can_continue_search = Search::can_advance(s, l);
    // A search that is still reading goes on by itself.
    let offer_more = can_continue_search && !search_pending;
    if search_pending {
        items =
            items.child(feedback::status_note(t("rune.loading")).key("sessions-search-loading"));
    } else if search_failed || !searching && l.linked.failed {
        items = items.child(feedback::error_note(t("rune.list_error")).key("sessions-list-error"));
    } else if !can_continue_search
        && active_favorites_only
        && count == 0
        && !(l.pending || l.linked.pending() || session_actions::is_auto_paging(s))
    {
        items = items.child(
            feedback::status_note(t("sessionList.favorite.empty")).key("sessions-favorites-empty"),
        );
    } else if !can_continue_search
        && filter_empty_state
        && count == 0
        && !(l.pending || l.linked.pending() || session_actions::is_auto_paging(s))
    {
        items = items
            .child(feedback::status_note(t("unifiedPicker.empty")).key("sessions-search-empty"));
    } else if !searching
        && count == 0
        && (l.pending || l.linked.pending() || session_actions::is_auto_paging(s))
        && l.error.is_none()
    {
        items = items
            .child(feedback::status_note(t("sessionList.loading.initial")).key("sessions-loading"));
    } else if !can_continue_search && !filter_empty_state && count == 0 && l.error.is_none() {
        items = items.child(feedback::status_note(t("rune.empty_sessions")).key("sessions-empty"));
    } else if !searching && count > 0 && l.error.is_none() && session_actions::is_auto_paging(s) {
        items = items.child(
            feedback::status_note(t("sessionList.loading.more")).key("sessions-more-loading"),
        );
    }
    if let Some(error) = l.error {
        items = items.child(feedback::error_note(t(error)).key("sessions-error"));
    }
    let catalogue_retry =
        !l.show_search && (l.error.is_some() || l.creation_uncertain || l.linked.failed);
    let show_retry = catalogue_retry || search_failed;
    if show_retry || offer_more {
        let footer = layout::action_row()
            .pad(Space::Sm)
            .key("sessions-footer")
            .child(
                layout::button_tx(
                    t(if show_retry {
                        "sessionList.loadError.retry"
                    } else {
                        "missionsPanel.pages.more"
                    }),
                    !workspace::input_ready(s) || search_pending,
                    screen::action_tx(scope, move |s, tx| {
                        if let Some(l) = s.screen.launcher_mut()
                            && (!catalogue_retry && (search_failed || can_continue_search))
                        {
                            if can_continue_search {
                                l.search_results.advance();
                            } else {
                                l.search_results.invalidate();
                            }
                            (s.wake)();
                            tx.instant();
                        } else {
                            launcher::list(s, false);
                        }
                    }),
                )
                .key("refresh-sessions"),
            );
        items = items.child(footer);
    }
    let mut pane = col()
        .full_width()
        .full_height()
        .key("sessions-sidebar-body");
    if floating {
        pane = shell::overlay_surface(pane);
    }
    pane = pane.child(header.key("sessions-toolbar")).children(search);
    if l.show_title {
        pane = pane.child(
            primitives::panel_band()
                .key("session-create-form")
                .child(
                    form_controls::build_text_input(
                        hinted_field(&l.title, t("rune.session_title"))
                            .label(t("rune.session_title"))
                            .autofill(rune::Autofill::Off)
                            .on_edit(screen::edit(scope, Editor::Title))
                            .on_key(editor_keys)
                            .on_submit(screen::action_tx(scope, launcher::create)),
                    )
                    .key("session-title"),
                )
                .child(
                    layout::button_tx(
                        t("rune.create"),
                        disabled || l.creation_uncertain || l.title.text.trim().is_empty(),
                        screen::action_tx(scope, launcher::create),
                    )
                    .key("create-session"),
                ),
        );
    }
    let open_menu_overlay = l
        .open_session_menu
        .as_ref()
        .filter(|(_, _, row_compact_desktop)| compact_actions || *row_compact_desktop)
        .and_then(|(id, _, row_compact_desktop)| {
            rows.iter().find(|entry| entry.id == *id).and_then(|entry| {
                let display_label = if entry.title.is_empty() {
                    labels.untitled
                } else {
                    entry.title.as_str()
                };
                let row_has_compact_trigger = compact_actions
                    || super::row_uses_compact_desktop_trigger(
                        width,
                        display_label,
                        entry.depth,
                        l.show_search,
                        entry.has_children || any_has_children,
                        super::badges::row_has_badge(s, &entry.id)
                            || session_actions::is_archived(s, &entry.id),
                    );
                row_has_compact_trigger.then_some((entry, *row_compact_desktop))
            })
        })
        .and_then(|(entry, row_compact_desktop)| {
            let id = entry.id.as_str();
            let raw_title = entry.title.as_str();
            let display_label = if raw_title.is_empty() {
                labels.untitled
            } else {
                raw_title
            };
            let menu = build_session_menu(
                scope,
                id,
                raw_title,
                display_label,
                session_actions::is_favorite(s, id),
                session_actions::favorite_disabled(s, id),
                session_actions::rename_disabled(s, id),
                disabled,
                session_actions::is_archived(s, id),
                session_actions::archive_disabled(s, id),
                session_actions::delete_disabled(s, id),
                touch,
                row_compact_desktop,
                &labels,
            );
            let (_, surface) = action_menu::view(
                &l.session_menu,
                session_menu_state,
                menu,
                theme::overflow_trigger(labels.more, compact_actions),
                menu_viewport,
            );
            surface
        });
    let list_scroll = s.tool_diff_preferences.session_list_scroll.clone();
    pane.child(
        layout::thin_scroll_bar(
            col()
                .full_width()
                .remaining()
                .key("session-list")
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .on_scroll_offset(move |at| {
                    list_scroll.set((at.offset[1], at.max[1]));
                })
                .child(items),
        )
        .on_hover_change(move |s: &mut State, hovered, tx| {
            if hovered {
                s.tool_diff_preferences.hovered_other_scrollers |=
                    crate::scroll_hover::HOVER_SESSION_LIST;
                tx.live_only();
            } else {
                s.tool_diff_preferences.hovered_other_scrollers &=
                    !crate::scroll_hover::HOVER_SESSION_LIST;
                if super::projection::has_deferred_activity_reorder(s) {
                    tx.instant();
                } else {
                    tx.live_only();
                }
            }
        }),
    )
    .children(open_menu_overlay)
}
