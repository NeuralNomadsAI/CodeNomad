use super::{
    badges::{descendant_activity, row_badge_info},
    focus::{RowFocus, parse_row_focus},
    menu::{RowLabels, build_session_menu, copy_session_id, session_menu_state},
    projection::{VisibleRow, selected_session},
};
use crate::{State, launcher, screen, shell::session_actions, workspace};
use rune::{El, Tx};
use rune_theme_codenomad::{
    action_menu, catalogue,
    layout::{self, Layout},
    shell::{
        icons::{ARCHIVE, ARCHIVE_RESTORE, COPY, PENCIL, ROTATE_CW, TRASH},
        notices::sidebar::{self as theme, RowActionTone, SessionRowSlots},
    },
};
use std::{collections::HashSet, rc::Rc};

fn known_session_tree<'a>(s: &'a State, root: &str) -> impl Iterator<Item = String> + 'a {
    let catalogue = s
        .screen
        .launcher()
        .and_then(|l| l.connection.as_ref().zip(l.project.as_ref()));
    let mut pending = vec![root.to_owned()];
    let mut visited = HashSet::new();
    std::iter::from_fn(move || {
        while let Some(id) = pending.pop() {
            if visited.insert(id.clone()) {
                if let Some((backend, project)) = catalogue {
                    pending.extend(
                        backend
                            .session_children(project, &id)
                            .into_iter()
                            .map(|child| child.id),
                    );
                }
                return Some(id);
            }
        }
        None
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn session_list_items(
    rows: Rc<Vec<VisibleRow>>,
    labels: Rc<RowLabels>,
    title: &str,
    render_locale: &'static str,
    width: f32,
    touch: bool,
    rtl: bool,
    compact_actions: bool,
    disabled: bool,
    navigation_blocked: bool,
    menu_viewport: f32,
    any_clearable: bool,
) -> El {
    let count = rows.len();
    let row_keys_version = {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        count.hash(&mut hasher);
        for row in rows.iter() {
            row.id.hash(&mut hasher);
        }
        (count, hasher.finish())
    };
    let any_has_children = rows.iter().any(|r| r.has_children);
    let for_key = rows.clone();
    let nav_rows = rows.clone();
    let nav_labels = labels.clone();
    let row_labels = labels;
    let row_data = rows;
    layout::session_rows(
        count,
        move |_s: &State, i, key| {
            key.push_str("session-row-");
            key.push_str(&for_key[i].id);
        },
        move |s: &State, i| {
            let Some(l) = s.screen.launcher() else {
                return rune::el();
            };
            let Some(entry) = row_data.get(i) else {
                return rune::el();
            };
            let title = if entry.title.is_empty() {
                row_labels.untitled
            } else {
                &entry.title
            };
            let id = entry.id.clone();
            let raw_title = entry.title.clone();
            let selected = selected_session(s) == Some(id.as_str());
            let row_key = format!("session-{id}");
            let (status_pill, status_clearable) = match row_badge_info(
                s,
                &id,
                workspace::active_session(s) == Some(id.as_str()),
                render_locale,
                &row_labels,
            ) {
                Some((kind, badge_label, tooltip, clearable)) => {
                    let pill = if clearable {
                        let clear_id = id.clone();
                        let clear_aria = catalogue::format(
                            render_locale,
                            "sessionList.status.clearAriaLabel",
                            &[("status", badge_label.as_ref())],
                        );
                        let clear_click: Rc<dyn Fn(&mut State, &mut Tx)> =
                            Rc::new(move |s: &mut State, tx: &mut Tx| {
                                if workspace::clear_session_badge(s, &clear_id) {
                                    tx.instant();
                                }
                            });
                        let mut pill = theme::session_status_pill(
                            &format!("session-status-{id}"),
                            kind,
                            badge_label.as_ref(),
                            Some(row_labels.status_clear),
                            Some(&clear_aria),
                            Some(clear_click.clone()),
                        );
                        if !touch {
                            if s.session_actions.badge_sweep.preview(&id) == Some(false) {
                                pill = theme::dim_session_status_pill(pill);
                            }
                            let scope = s.input_scope.clone();
                            pill = s.session_actions.badge_sweep.control(
                                pill,
                                "session-badge-clear",
                                id.clone(),
                                true,
                                rune_theme_codenomad::toggle_sweep::Timing::OnRelease,
                                move |s, tx| clear_click(s, tx),
                                move |s: &mut State, ids, _value, tx| {
                                    if !s.current_scope(&scope) {
                                        return;
                                    }
                                    let mut any = false;
                                    for session_id in ids {
                                        any |= workspace::clear_session_badge(s, &session_id);
                                    }
                                    if any {
                                        tx.instant();
                                    }
                                },
                            );
                        }
                        pill
                    } else {
                        theme::session_status_pill::<State>(
                            &format!("session-status-{id}"),
                            kind,
                            badge_label.as_ref(),
                            tooltip.as_deref(),
                            None,
                            None,
                        )
                    };
                    (Some((pill, badge_label)), clearable)
                }
                None => (None, false),
            };
            let expander = if entry.has_children {
                let activity = descendant_activity(s, entry.parent_archived, &entry.descendants);
                let base_aria = catalogue::format(
                    render_locale,
                    if entry.expanded {
                        "sessionList.expand.collapseAriaLabel"
                    } else {
                        "sessionList.expand.expandAriaLabel"
                    },
                    &[],
                );
                let base_title = catalogue::format(
                    render_locale,
                    if entry.expanded {
                        "sessionList.expand.collapseTitle"
                    } else {
                        "sessionList.expand.expandTitle"
                    },
                    &[],
                );
                let (aria, tip) = if let Some(summary) = activity.summary(render_locale) {
                    (
                        catalogue::format(
                            render_locale,
                            "sessionList.expand.withChildActivity",
                            &[("action", &base_aria), ("activity", &summary)],
                        ),
                        catalogue::format(
                            render_locale,
                            "sessionList.expand.withChildActivity",
                            &[("action", &base_title), ("activity", &summary)],
                        ),
                    )
                } else {
                    (base_aria, base_title)
                };
                let can_clear = |s: &State, id: &str| {
                    matches!(
                        workspace::session_badge_state(s, id),
                        Some(
                            workspace::SessionRowStatus::Idle
                                | workspace::SessionRowStatus::Interrupted
                        )
                    )
                };
                let mark_read = (any_clearable
                    && (can_clear(s, &id)
                        || entry.descendants.iter().any(|(desc, _)| can_clear(s, desc))))
                .then(|| {
                    let root = id.clone();
                    Rc::new(screen::action_tx(&s.input_scope, move |s, tx| {
                        let ids: Vec<_> = known_session_tree(s, &root)
                            .filter(|id| can_clear(s, id))
                            .collect();
                        for id in ids {
                            if workspace::clear_session_badge(s, &id) {
                                tx.instant();
                            }
                        }
                    })) as Rc<dyn Fn(&mut State, &mut Tx)>
                });
                let expand_id = id.clone();
                Some(theme::row_expander(
                    &format!("session-expand-{id}"),
                    entry.expanded,
                    activity.highest_kind(),
                    &aria,
                    &tip,
                    Some(theme::MarkTreeRead {
                        label: row_labels.mark_tree_read,
                        action: mark_read,
                    }),
                    screen::action_tx(&s.input_scope, move |s, _tx| {
                        session_actions::toggle_expanded(s, expand_id.clone())
                    }),
                ))
            } else if any_has_children {
                Some(theme::row_expander_spacer())
            } else {
                None
            };
            let checkbox = l.show_search.then(|| {
                let mut thread_ids = Vec::with_capacity(1 + entry.descendants.len());
                thread_ids.push(id.clone());
                thread_ids.extend(entry.descendants.iter().map(|(desc, _)| desc.clone()));
                let checked = thread_ids
                    .iter()
                    .all(|tid| session_actions::is_selected(s, tid));
                let click = |ids: Vec<String>| {
                    screen::action_tx(&s.input_scope, move |s, tx| {
                        session_actions::toggle_selected_many(s, ids.clone(), !checked, tx)
                    })
                };
                let button = rune_theme_codenomad::selection_controls::Checkbox::row_cell(
                    row_labels.select_checkbox,
                    checked,
                )
                .on_toggle_tx(click(thread_ids.clone()))
                .build()
                .key(format!("session-select-{id}"))
                .help(row_labels.select_checkbox);
                if touch {
                    return button;
                }
                let scope = s.input_scope.clone();
                let click = click(thread_ids.clone());
                s.session_actions.selection_sweep.control(
                    button,
                    "session-selection",
                    thread_ids,
                    checked,
                    rune_theme_codenomad::toggle_sweep::Timing::Live,
                    click,
                    move |s: &mut State, threads, selected, tx| {
                        if s.current_scope(&scope)
                            && s.screen.launcher().is_some_and(|l| l.show_search)
                        {
                            session_actions::toggle_selected_many(
                                s,
                                threads.into_iter().flatten().collect(),
                                selected,
                                tx,
                            );
                        }
                    },
                )
            });
            let favorite = session_actions::is_favorite(s, &id);
            let fav_disabled = session_actions::favorite_disabled(s, &id);
            let ren_disabled = session_actions::rename_disabled(s, &id);
            let archived = session_actions::is_archived(s, &id);
            let archived_pill = archived.then(|| {
                (
                    theme::session_archived_pill(
                        &format!("session-archived-{id}"),
                        row_labels.status_archived,
                        selected,
                    ),
                    row_labels.status_archived,
                )
            });
            let arch_disabled = session_actions::archive_disabled(s, &id);
            let del_disabled = session_actions::delete_disabled(s, &id);
            let row_compact_desktop = !compact_actions
                && super::row_uses_compact_desktop_trigger(
                    width,
                    title,
                    entry.depth,
                    l.show_search,
                    expander.is_some(),
                    status_pill.is_some() || archived_pill.is_some(),
                );
            let row_compact_actions = compact_actions || row_compact_desktop;
            let (inline_actions, overflow_trigger) = if row_compact_actions {
                let menu = build_session_menu(
                    &s.input_scope,
                    &id,
                    &raw_title,
                    title,
                    favorite,
                    fav_disabled,
                    ren_disabled,
                    disabled,
                    archived,
                    arch_disabled,
                    del_disabled,
                    touch,
                    row_compact_desktop,
                    &row_labels,
                );
                let (trigger, _) = action_menu::view(
                    &l.session_menu,
                    session_menu_state,
                    menu,
                    theme::overflow_trigger(row_labels.more, compact_actions),
                    menu_viewport,
                );
                (Vec::new(), Some(trigger))
            } else {
                let fav_id = id.clone();
                let rename_id = id.clone();
                let rename_title = raw_title.clone();
                let rename_key = format!("session-rename-{id}");
                let rename_return = rename_key.clone();
                let copy_id = id.clone();
                let reload_id = id.clone();
                let arch_id = id.clone();
                let del_id = id.clone();
                let del_label = title.to_owned();
                let del_key = format!("session-delete-{id}");
                let del_return = del_key.clone();
                let actions = vec![
                    theme::row_action(
                        &rename_key,
                        &PENCIL,
                        row_labels.rename,
                        ren_disabled,
                        RowActionTone::Default,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            session_actions::open_rename(
                                s,
                                rename_id.clone(),
                                rename_title.clone(),
                                Some(rename_return.clone()),
                                tx,
                            )
                        }),
                    ),
                    theme::row_action(
                        &format!("session-copy-{id}"),
                        &COPY,
                        row_labels.copy,
                        false,
                        RowActionTone::Default,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            copy_session_id(s, &copy_id, tx)
                        }),
                    ),
                    theme::row_action(
                        &format!("session-reload-{id}"),
                        &ROTATE_CW,
                        row_labels.reload,
                        disabled,
                        RowActionTone::Default,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            launcher::reload_session(s, reload_id.clone(), tx)
                        }),
                    ),
                    theme::row_action(
                        &format!("session-archive-{id}"),
                        if archived { &ARCHIVE_RESTORE } else { &ARCHIVE },
                        if archived {
                            row_labels.restore
                        } else {
                            row_labels.archive
                        },
                        arch_disabled,
                        RowActionTone::Default,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            session_actions::toggle_archive(s, arch_id.clone(), tx)
                        }),
                    ),
                    theme::row_action(
                        &del_key,
                        &TRASH,
                        row_labels.delete,
                        del_disabled,
                        RowActionTone::Danger,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            session_actions::request_delete(
                                s,
                                del_id.clone(),
                                del_label.clone(),
                                Some(del_return.clone()),
                                tx,
                            )
                        }),
                    ),
                    theme::row_favorite(
                        &format!("session-favorite-{id}"),
                        if favorite {
                            row_labels.favorite_remove
                        } else {
                            row_labels.favorite_add
                        },
                        fav_disabled,
                        favorite,
                        screen::action_tx(&s.input_scope, move |s, tx| {
                            session_actions::toggle_favorite(s, fav_id.clone(), tx)
                        }),
                    ),
                ];
                (actions, None)
            };
            let reveal_actions = l.hovered_session_row.as_deref() == Some(id.as_str())
                || s.session_actions.focused_row() == Some(id.as_str())
                || l.focused_session_row.as_deref() == Some(id.as_str())
                || l.open_session_menu
                    .as_ref()
                    .is_some_and(|(open_id, _, _)| open_id == &id);
            let favorite_pin =
                favorite.then(|| theme::favorite_indicator(&format!("session-favorite-pin-{id}")));
            let hover_scope = s.input_scope.clone();
            let hover_id = id.clone();
            theme::session_row(
                &row_key,
                title,
                selected,
                reveal_actions,
                navigation_blocked,
                i + 1 == count,
                entry.is_subsession,
                compact_actions,
                SessionRowSlots {
                    depth: entry.depth,
                    expanded: entry.has_children.then_some(entry.expanded),
                    pos_in_set: Some((entry.pos_in_set, entry.set_size)),
                    checkbox,
                    expander,
                    archived_pill,
                    status_pill,
                    status_clearable,
                    favorite_pin,
                    inline_actions,
                    overflow_trigger,
                },
                screen::action_tx(&s.input_scope, move |s, tx| {
                    tx.focus(format!("session-{id}"), tx.focus_visible());
                    if s.screen.launcher().is_some_and(|l| !l.can_select_session()) {
                        return;
                    }
                    launcher::choose(s, id.clone(), tx);
                    tx.instant();
                    if !s.screen.is_launcher()
                        && workspace::active_session(s) == Some(id.as_str())
                        && let Some(a) = s.agent.as_mut()
                    {
                        a.focus_session_request(&id);
                    }
                }),
            )
            .on_hover_change(move |s: &mut State, inside, tx| {
                if !s.current_scope(&hover_scope) {
                    return;
                }
                if let Some(l) = s.screen.launcher_mut() {
                    if inside {
                        if l.hovered_session_row.as_deref() != Some(hover_id.as_str()) {
                            l.hovered_session_row = Some(hover_id.clone());
                            tx.instant();
                        }
                    } else if l.hovered_session_row.as_deref() == Some(hover_id.as_str()) {
                        l.hovered_session_row = None;
                        tx.instant();
                    }
                }
            })
            .content_direction()
        },
    )
    .virtual_rows_version(row_keys_version)
    .role("tree")
    .label(title)
    .focus_group()
    .on_key(move |s: &mut State, event, tx| {
        if event.mods != rune::Mods::default() || nav_rows.is_empty() {
            return false;
        }
        let Some(focused) = tx.focused().map(str::to_owned) else {
            return false;
        };
        let Some((current_id, part)) = parse_row_focus(&focused) else {
            return false;
        };
        let Some(pos) = nav_rows.iter().position(|row| row.id == current_id) else {
            return false;
        };
        let forward = if rtl {
            rune::Key::Left
        } else {
            rune::Key::Right
        };
        let backward = if rtl {
            rune::Key::Right
        } else {
            rune::Key::Left
        };
        let vertical_target = match event.key {
            rune::Key::Down => Some((pos + 1).min(nav_rows.len() - 1)),
            rune::Key::Up => Some(pos.saturating_sub(1)),
            rune::Key::Home => Some(0),
            rune::Key::End => Some(nav_rows.len() - 1),
            _ => None,
        };
        if let Some(next) = vertical_target {
            if next != pos {
                let target_id = &nav_rows[next].id;
                tx.scroll_into_view_in("session-list", format!("session-row-{target_id}"));
                tx.focus(format!("session-{target_id}"), true);
                if let Some(l) = s.screen.launcher_mut() {
                    l.focused_session_row = Some(target_id.clone());
                }
                return true;
            }
            return false;
        }
        if event.key == forward || event.key == backward {
            let entry = &nav_rows[pos];
            let mut slots: Vec<(RowFocus, String)> = Vec::new();
            if s.screen.launcher().is_some_and(|l| l.show_search) {
                slots.push((RowFocus::Checkbox, format!("session-select-{current_id}")));
            }
            if entry.has_children {
                slots.push((RowFocus::Expand, format!("session-expand-{current_id}")));
            }
            slots.push((RowFocus::Main, format!("session-{current_id}")));
            let selected = workspace::active_session(s) == Some(current_id);
            let badge_info = row_badge_info(s, current_id, selected, render_locale, &nav_labels);
            if part == RowFocus::Status
                || badge_info
                    .as_ref()
                    .is_some_and(|(_, _, _, clearable)| *clearable)
            {
                slots.push((RowFocus::Status, format!("session-status-{current_id}")));
            }
            let nav_title = if entry.title.is_empty() {
                nav_labels.untitled
            } else {
                entry.title.as_str()
            };
            let nav_compact_desktop = !compact_actions
                && super::row_uses_compact_desktop_trigger(
                    width,
                    nav_title,
                    entry.depth,
                    s.screen.launcher().is_some_and(|l| l.show_search),
                    entry.has_children || any_has_children,
                    badge_info.is_some() || session_actions::is_archived(s, current_id),
                );
            if compact_actions || nav_compact_desktop {
                slots.push((
                    RowFocus::Overflow,
                    format!("session-actions-{current_id}:trigger"),
                ));
            } else {
                // Keep the currently focused slot in order even if it became disabled mid-flight
                // so Left/Right can always move away to neighboring enabled actions.
                if part == RowFocus::Rename || !session_actions::rename_disabled(s, current_id) {
                    slots.push((RowFocus::Rename, format!("session-rename-{current_id}")));
                }
                slots.push((RowFocus::Copy, format!("session-copy-{current_id}")));
                if part == RowFocus::Reload || !disabled {
                    slots.push((RowFocus::Reload, format!("session-reload-{current_id}")));
                }
                if part == RowFocus::Archive || !session_actions::archive_disabled(s, current_id) {
                    slots.push((RowFocus::Archive, format!("session-archive-{current_id}")));
                }
                if part == RowFocus::Delete || !session_actions::delete_disabled(s, current_id) {
                    slots.push((RowFocus::Delete, format!("session-delete-{current_id}")));
                }
                if part == RowFocus::Favorite || !session_actions::favorite_disabled(s, current_id)
                {
                    slots.push((RowFocus::Favorite, format!("session-favorite-{current_id}")));
                }
            }
            let Some(idx) = slots.iter().position(|(slot, _)| *slot == part) else {
                return false;
            };
            let target = if event.key == forward {
                slots.get(idx + 1).map(|(_, k)| k.clone())
            } else {
                idx.checked_sub(1)
                    .and_then(|i| slots.get(i))
                    .map(|(_, k)| k.clone())
            };
            if let Some(target) = target {
                tx.focus_when_shown(target, true);
                if let Some(l) = s.screen.launcher_mut() {
                    l.focused_session_row = Some(current_id.to_owned());
                }
                return true;
            }
            return false;
        }
        false
    })
}
