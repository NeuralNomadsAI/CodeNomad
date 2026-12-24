use super::{close, header_visible, is_open, select, state, visible};
use crate::{
    State, screen,
    strings::{locale, t},
};
use codenomad_client::search::{Kind, Ranked};
use rune::{Cx, El, Tx};
use rune_theme_codenomad::{
    TextRole, catalogue, feedback,
    layout::{self, Layout},
    primitives,
    search_field::{FieldSize, SearchField},
    timeline::search,
};

pub(crate) fn trigger(s: &State) -> Option<El> {
    header_visible(s).then(|| {
        let open = is_open(s);
        search::toggle(
            t("messageSection.search.ariaLabel"),
            open,
            screen::action_tx(&s.input_scope, toggle),
        )
        .help(crate::settings::with_shortcut_label(
            s,
            t("messageSection.search.ariaLabel"),
            "session-search",
        ))
        .key("history-search-toggle")
    })
}

pub(super) fn return_focus_key(s: &State) -> &'static str {
    s.shell.search_return_focus_key(s)
}

pub(crate) fn toggle(s: &mut State, tx: &mut Tx) {
    if is_open(s) {
        close(s);
    } else {
        if !visible(s) && header_visible(s) {
            if crate::git::has_preview(s) {
                crate::git::close_preview(s);
            }
            if crate::files::has_preview(s)
                && let Some(files) = &mut s.files
            {
                files.close_reader();
            }
            if crate::workspace::mission_has_reader(s) {
                let _ = crate::workspace::close_mission_reader(s);
            }
        }
        super::open(s, tx);
    }
}

fn button(s: &State, id: &str, label: &str, f: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    layout::button_tx(t(label), false, screen::action_tx(&s.input_scope, f)).key(id)
}

pub(crate) const HOST: &str = "history-search-host";
const WINDOW: &str = "history-search";
const BODY: &str = "history-search-body";
const RESULTS: &str = "history-search-results";

pub(super) fn hit_key(hit: &codenomad_client::search::Hit) -> String {
    format!("history-hit-{}-{}", hit.session, hit.message)
}

fn drag(s: &mut State, gesture: search::WindowDrag, tx: &mut Tx) {
    let model = state(s);
    if matches!(gesture, search::WindowDrag::Start) {
        let [x, y, _, _] = model.frame.0.get();
        model.drag = Some(([x, y], model.position));
    } else if let Some(([x, y], original)) = model.drag {
        let delta = match gesture {
            search::WindowDrag::Start => return,
            search::WindowDrag::Move(at) => Some(at),
            search::WindowDrag::End(at) => {
                model.drag = None;
                at
            }
        };
        model.position = delta.map(|[dx, dy]| [x + dx, y + dy]).or(original);
        tx.instant();
    }
}

pub(crate) fn overlay(s: &State, cx: &Cx<State>, layers: &mut Vec<El>) {
    let mut picker = Vec::new();
    let host = cx.window_layout(HOST).unwrap_or_default();
    if let Some(panel) = panel(s, host[2], &mut picker) {
        let m = &s.transcript_display.timeline.search;
        let height = cx.layout_with(WINDOW, |rect| rect[3]).unwrap_or_default();
        layers.push(search::floating(panel, m.position, host, height));
        layers.extend(picker);
    }
}

fn panel(s: &State, host_width: f32, layers: &mut Vec<El>) -> Option<El> {
    if !is_open(s) {
        return None;
    }
    let model = &s.transcript_display.timeline.search;
    let scope = s.input_scope.clone();
    let labels = [t("history.session"), t("history.workspace")];
    let selected = labels[usize::from(model.ranked)];
    let choose = scope.clone();
    let picker = search::scope_picker(
        "history-search-scope",
        &labels,
        format!("{}: {selected}", t("history.scope")),
    )
    .current(Some(selected))
    .open(model.scope_open)
    .on_toggle(screen::action(&scope, |s| {
        state(s).scope_open = !state(s).scope_open
    }))
    .on_close(screen::action(&scope, |s| state(s).scope_open = false))
    .on_choose(move |s: &mut State, label, _| {
        if !s.current_scope(&choose) {
            return;
        }
        let ranked = label == labels[1];
        state(s).scope_open = false;
        if ranked != state(s).ranked {
            super::clear_selection(s);
            let model = state(s);
            model.ranked = ranked;
            model.reset_for_new_search();
        }
    });
    let drag_scope = scope.clone();
    let drag_spacer = search::drag_handle(move |s: &mut State, gesture, tx| {
        if s.current_scope(&drag_scope) {
            drag(s, gesture, tx)
        }
    })
    .key("history-search-drag");
    let scope_control = search::build_scope(picker, layers);
    let technical_control = rune_theme_codenomad::selection_controls::Checkbox::compact(
        t("history.technical"),
        model.technical,
    )
    .primary_label()
    .on_toggle(screen::action(&scope, |s| {
        super::clear_selection(s);
        let model = state(s);
        model.technical = !model.technical;
        model.reset_for_new_search();
    }))
    .build()
    .key("history-search-technical");
    use rune_theme_codenomad::window_control::{CloseKind, close_button};
    let close_control = close_button(
        CloseKind::Window,
        t("messageSection.search.closeAriaLabel"),
        screen::action_tx(&scope, |s, tx| {
            let target = return_focus_key(s);
            close(s);
            tx.focus(target, true);
        }),
    )
    .help(t("messageSection.search.closeAriaLabel"))
    .key("history-search-close");
    let toolbar = if search::toolbar_wraps(host_width) {
        search::toolbar_stacked(
            [scope_control, drag_spacer, close_control],
            technical_control,
        )
    } else {
        search::toolbar_row([scope_control, technical_control, drag_spacer, close_control])
    };
    let change = screen::action_tx(&scope, super::query_changed);
    let input = layout::hinted_field(&model.query, t("messageSection.search.placeholder"))
        .label(t("messageSection.search.ariaLabel"))
        .input_mode(rune::InputMode::Search)
        .autofill(rune::Autofill::Off)
        .on_edit({
            let scope = scope.clone();
            move |s: &mut State| {
                if s.current_scope(&scope) {
                    &mut state(s).query
                } else {
                    &mut s.rejected_edit
                }
            }
        })
        .on_change(change)
        .on_key(super::keys);
    let pending = model.is_pending(s.transcript_display.timeline.online);
    let hits_len = model.page().map_or(0, |p| p.hits.len());
    let has_hits = hits_len > 0;
    let status_el = if model.query.text.trim().is_empty() && model.text.is_empty() {
        Some(search::count_label(t("messageSection.search.count.empty")))
    } else if let Some(hint) = model.minimum_hint() {
        Some(search::count_label(hint).key("history-search-min-chars"))
    } else if pending {
        Some(search::count_label(t(
            "messageSection.search.count.searching",
        )))
    } else if model.error {
        Some(search::count_label(t("messageSection.search.failed")))
    } else if matches!(
        model.results,
        Some(Ranked::Unsupported | Ranked::RestartRequired)
    ) {
        Some(search::count_label(t("history.rankedUnavailable")))
    } else if has_hits {
        let current = model.selected.map_or(0, |i| (i + 1).min(hits_len));
        let text = catalogue::format(
            locale(),
            "messageSection.search.count.matches",
            &[
                ("current", &current.to_string()),
                ("total", &hits_len.to_string()),
            ],
        );
        Some(search::count_label(text).key("history-search-count"))
    } else if model.results.is_some() {
        Some(search::count_label(t("messageSection.search.count.none")))
    } else {
        None
    };
    let has_body = pending
        || model.error
        || s.transcript_display.timeline.jump.filtered
        || model.results.is_some()
        || model.open_error;
    let prev_btn = search::nav_button(
        false,
        t("messageSection.search.previousAriaLabel"),
        !has_hits,
        screen::action_tx(&scope, |s, tx| super::move_match(s, tx, false)),
    )
    .help(crate::settings::with_shortcut_label(
        s,
        t("messageSection.search.previousAriaLabel"),
        "search-prev-result",
    ))
    .key("history-search-prev");
    let next_btn = search::nav_button(
        true,
        t("messageSection.search.nextAriaLabel"),
        !has_hits,
        screen::action_tx(&scope, |s, tx| super::move_match(s, tx, true)),
    )
    .help(crate::settings::with_shortcut_label_excluding(
        s,
        t("messageSection.search.nextAriaLabel"),
        "search-next-result",
        &["search-prev-result"],
    ))
    .key("history-search-next");
    let search_bar = SearchField::row(input, super::FIELD)
        .row_key("history-search-row")
        .field_size(FieldSize::Prominent)
        .clear_button_with_key(
            !model.query.text.is_empty(),
            "history-search-clear",
            t("sessionList.status.clear"),
            screen::action_tx(&scope, super::clear_query),
        )
        .status_opt(status_el)
        .navigation(prev_btn, next_btn)
        .bottom_border_if(
            has_body,
            rune_theme_codenomad::search_field::SearchBorder::Base,
        )
        .build()
        .role("search")
        .label_static(t("messageSection.search.ariaLabel"));
    let body_scroll = model.body_scroll.0.clone();
    let mut frame = crate::scroll_hover::track_other_scroller_hover(
        search::body(has_body)
            .key(BODY)
            .on_scroll_offset(move |at| {
                body_scroll.set(at);
            }),
        crate::scroll_hover::HOVER_SEARCH_BODY,
    );
    if pending {
        frame = frame.child(search::status_banner(
            "history-search-searching",
            t("messageSection.search.searching"),
            false,
        ));
    }
    if model.error {
        let unreadable = crate::timeline::history_unreadable(s);
        let message =
            unreadable.map_or("messageSection.search.failed", |cause| cause.message_key());
        frame = frame.child(
            layout::action_row()
                .key("history-search-error-row")
                .child(
                    rune_theme_codenomad::feedback::inline_error(t(message))
                        .key("history-search-error")
                        .remaining(),
                )
                .children(unreadable.is_none().then(|| {
                    button(
                        s,
                        "history-search-retry",
                        "messageSection.search.retry",
                        |s, _| {
                            super::clear_selection(s);
                            state(s).run();
                        },
                    )
                })),
        );
    }
    if s.transcript_display.timeline.jump.filtered {
        frame = frame.child(
            rune_theme_codenomad::feedback::inline_error(t("history.destinationFiltered"))
                .key("history-search-filtered"),
        );
    }
    match &model.results {
        Some(Ranked::Unsupported) => {
            frame = frame.child(
                feedback::status_note(t("history.rankedUnsupported"))
                    .key("history-search-unsupported"),
            )
        }
        Some(Ranked::RestartRequired) => {
            frame = frame.child(
                rune_theme_codenomad::card::Card::inset()
                    .key("history-search-restart-row")
                    .no_gap()
                    .child(
                        layout::action_row()
                            .child(
                                primitives::caption(t("history.rankedRestart"))
                                    .role("status")
                                    .key("history-search-restart")
                                    .remaining(),
                            )
                            .child(button(
                                s,
                                "history-search-fresh",
                                "history.searchFresh",
                                |s, _| state(s).reset_for_new_search(),
                            )),
                    )
                    .build(),
            )
        }
        Some(Ranked::Ranked {
            page,
            capped,
            examined_before,
            exclusions,
            ..
        }) => {
            frame = frame.child(
                primitives::caption(catalogue::format(
                    locale(),
                    if model.ranked {
                        "history.rankedProgress"
                    } else {
                        "history.searchProgress"
                    },
                    &[
                        ("matches", &super::offered_hits(s).len().to_string()),
                        ("messages", &page.scanned.to_string()),
                    ],
                ))
                .role("status")
                .key("history-search-progress"),
            );
            if model.ranked {
                let note = if page.scanned == 0 {
                    "history.rankedEmpty"
                } else if *examined_before == 0 {
                    "history.rankedRecent"
                } else {
                    "history.rankedRange"
                };
                frame = frame.child(
                    primitives::caption(catalogue::format(
                        locale(),
                        note,
                        &[
                            ("messages", &page.scanned.to_string()),
                            ("start", &(examined_before + 1).to_string()),
                            ("end", &(examined_before + page.scanned).to_string()),
                        ],
                    ))
                    .key("history-search-window"),
                );
            }
            if *capped {
                frame = frame.child(
                    primitives::caption(t("history.rankedCapped")).key("history-search-capped"),
                );
            }
            if !exclusions.is_empty() {
                frame = frame.child(
                    primitives::caption(t("history.rankedExcluded")).key("history-search-excluded"),
                );
            }
            if page.skipped > 0 {
                frame = frame.child(
                    primitives::caption(catalogue::format(
                        locale(),
                        "history.skipped",
                        &[("count", &page.skipped.to_string())],
                    ))
                    .key("history-search-skipped"),
                );
            }
            let terms = if model.ranked {
                search::terms(&model.text)
            } else if !model.text.is_empty() {
                vec![model.text.clone()]
            } else {
                Vec::new()
            };
            let launch = s.screen.launcher();
            let groups = group_starts(&page.hits);
            if !page.hits.is_empty() {
                let results_scroll = model.results_scroll.0.clone();
                frame = frame.child(
                    search::results()
                        .key(RESULTS)
                        .on_scroll_offset(move |at| {
                            results_scroll.set(at);
                        })
                        .children(super::offered_hits(s).into_iter().flat_map(|i| {
                            let hit = &page.hits[i];
                            let group = format!("history-result-group-{}", groups[i]);
                            let header = (model.ranked && groups[i] == i)
                                .then(|| {
                                    let untitled = t("sessionList.session.untitled");
                                    let (title, slug) = match model.labels.get(&hit.session) {
                                        Some(Some((title, slug))) => {
                                            (title.as_str(), Some(slug.as_str()))
                                        }
                                        Some(None) => (t("history.sessionUnavailable"), None),
                                        None => (
                                            launch
                                                .and_then(|l| {
                                                    l.sessions.iter().find(|r| r.id == hit.session)
                                                })
                                                .map_or(untitled, |row| row.title.as_str()),
                                            None,
                                        ),
                                    };
                                    let title = if title.is_empty() { untitled } else { title };
                                    let worktree =
                                        slug.and_then(|slug| crate::git::history_worktree(s, slug));
                                    let label = worktree.as_ref().map_or_else(
                                        || title.to_owned(),
                                        |wt| format!("{title} · {wt}"),
                                    );
                                    layout::action_row()
                                        .role("heading")
                                        .label(label)
                                        .child(
                                            primitives::clipped(title, TextRole::Label).remaining(),
                                        )
                                        .children(worktree.map(|wt| {
                                            let tip = catalogue::format(
                                                locale(),
                                                "sessionList.worktree.tooltip",
                                                &[("worktree", wt)],
                                            );
                                            rune_theme_codenomad::chip::status_badge(wt)
                                                .role("note")
                                                .key(format!(
                                                    "history-result-worktree-{}",
                                                    groups[i]
                                                ))
                                                .help(tip)
                                        }))
                                })
                                .map(|header| header.key(group.clone()));
                            let kind = t(match hit.kind {
                                Kind::Text => "history.text",
                                Kind::Tool => "history.tool",
                                Kind::Reasoning => "history.reasoning",
                            });
                            let key = hit_key(hit);
                            let id = hit.clone();
                            let activate = move |s: &mut State, tx: &mut Tx| {
                                if state(s).page().and_then(|p| p.hits.get(i)) == Some(&id) {
                                    select(s, i, tx);
                                }
                            };
                            let click = screen::action_tx(&s.input_scope, activate.clone());
                            let keyboard = screen::action_tx(&s.input_scope, activate);
                            let result = search::result_button(
                                kind,
                                &hit.excerpt,
                                &terms,
                                model.ranked,
                                model.selected == Some(i),
                            )
                            .on_press(click)
                            .on_key(move |s, event, tx| {
                                let activate = event.key == rune::Key::Enter
                                    || matches!(&event.key, rune::Key::Text(ch) if ch == " ");
                                if !activate || event.mods != rune::Mods::default() {
                                    return false;
                                }
                                if !tx.key_repeat() {
                                    keyboard(s, tx);
                                }
                                true
                            })
                            .key(key);
                            header.into_iter().chain(std::iter::once(if model.ranked {
                                result.described_by(group)
                            } else {
                                result
                            }))
                        }))
                        .hover_scrollbar(),
                );
            }
            if let Some(hit) = model.selected.and_then(|index| page.hits.get(index))
                && s.transcript_display
                    .timeline
                    .backend
                    .as_ref()
                    .is_some_and(|backend| backend.session != hit.session)
            {
                frame = frame.child(preview(s, model, hit, &terms));
            }
            if let Some(cursor) = &page.cursor {
                let cursor = cursor.clone();
                frame = frame.child(
                    layout::action_row().child(
                        layout::button_tx(
                            t(if model.ranked {
                                "history.furtherBack"
                            } else {
                                "history.more"
                            }),
                            pending,
                            screen::action_tx(&s.input_scope, move |s, tx| {
                                super::clear_selection(s);
                                let model = state(s);
                                model.auto_placed = None;
                                model.cursor = Some(cursor.clone());
                                model.run();
                                tx.scroll_to_y(RESULTS, 0.);
                                tx.scroll_to_y(BODY, 0.);
                            }),
                        )
                        .key("history-search-more"),
                    ),
                );
            }
            if page.hits.is_empty() && !pending && !model.error {
                frame = frame.child(search::status_banner(
                    "history-search-empty",
                    t("messageSection.search.noVisibleMatches"),
                    true,
                ));
            }
        }
        _ => {}
    }
    Some(
        search::panel()
            .key(WINDOW)
            .on_background_press(|_: &mut State, tx: &mut Tx| tx.live_only())
            .role("region")
            .label_static(t("messageSection.search.ariaLabel"))
            .drawn_rect_into(&model.frame.0)
            .on_key_preview({
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    if !s.current_scope(&scope)
                        || super::state(s).query.is_composing()
                        || !tx.focus_within(super::FIELD)
                    {
                        return false;
                    }
                    let previous =
                        crate::settings::matches_shortcut(s, "search-prev-result", event, tx);
                    if previous
                        || crate::settings::matches_shortcut(s, "search-next-result", event, tx)
                    {
                        super::move_match(s, tx, !previous);
                        return true;
                    }
                    false
                }
            })
            .on_key_up(move |s: &mut State, event, tx| {
                if !s.current_scope(&scope) || super::state(s).query.is_composing() {
                    return false;
                }
                if event.key == rune::Key::Escape && event.mods == rune::Mods::default() {
                    return true;
                }
                tx.focus_within(super::FIELD)
                    && (crate::settings::matches_shortcut(s, "search-prev-result", event, tx)
                        || crate::settings::matches_shortcut(s, "search-next-result", event, tx))
            })
            .child(toolbar)
            .child(search_bar)
            .child(frame.hover_scrollbar()),
    )
}

fn preview(
    s: &State,
    model: &super::Search,
    hit: &codenomad_client::search::Hit,
    terms: &[String],
) -> El {
    let data = model.preview.body.as_ref();
    let (title, slug) = data
        .map(|body| (body.title.as_str(), body.slug.as_str()))
        .or_else(|| {
            model
                .labels
                .get(&hit.session)
                .and_then(|label| label.as_ref())
                .map(|(title, slug)| (title.as_str(), slug.as_str()))
        })
        .unwrap_or_default();
    let title = if title.is_empty() {
        t("sessionList.session.untitled")
    } else {
        title
    };
    let worktree = (!slug.is_empty())
        .then(|| crate::git::history_worktree(s, slug))
        .flatten();
    let age = data
        .and_then(|data| data.created)
        .map(|created| super::preview::age(created, crate::platform::storage::unix_millis()));
    let body = search::preview_blocks()
        .children(model.preview.pending().then(|| {
            primitives::caption(t("messageSection.search.searching"))
                .role("status")
                .key("history-preview-searching")
        }))
        .children(model.preview.failed.then(|| {
            rune_theme_codenomad::feedback::inline_error(t("messageSection.search.failed"))
                .key("history-preview-error")
        }))
        .children(model.open_error.then(|| {
            rune_theme_codenomad::feedback::inline_error(t("history.openFailed"))
                .key("history-preview-open-error")
        }))
        .children(
            super::preview::blocks(hit, data.map_or(&[], |data| data.blocks.as_slice()))
                .map(|block| search::excerpt(block, terms, model.ranked)),
        );
    let disabled = model.destination.is_some();
    let open = layout::button_tx(
        t("history.openSession"),
        disabled,
        screen::action_tx(&s.input_scope, super::open_result),
    )
    .key("history-search-open");
    search::preview(title, worktree, age, open, body.hover_scrollbar())
        .key("history-inter-session-preview")
}

pub(super) fn group_starts(hits: &[codenomad_client::search::Hit]) -> Vec<usize> {
    let mut start = 0;
    hits.iter()
        .enumerate()
        .map(|(i, hit)| {
            if i == 0 || hits[i - 1].session != hit.session {
                start = i;
            }
            start
        })
        .collect()
}
