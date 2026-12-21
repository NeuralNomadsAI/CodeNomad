use super::*;
use crate::git::{
    changes::{self, SECTIONS},
    menu,
};

pub(super) fn view(
    s: &State,
    ui: &Ui,
    width: f32,
    scroll_panel: bool,
    overlay: &mut Vec<El>,
) -> El {
    let mut body =
        files_panel::saved_scroll::<State>("git-changes-body", &ui.changes_scroll, scroll_panel)
            .on_drawn_layout_tx(action(s, |s, bounds, _| {
                if let Some(ui) = &mut s.git.owner {
                    ui.body_bounds = bounds;
                }
            }))
            .on_key({
                let scope = s.input_scope.clone();
                move |s: &mut State, key, _| {
                    if key.key == rune::Key::Escape
                        && key.mods == rune::Mods::default()
                        && s.current_scope(&scope)
                        && let Some(ui) = &mut s.git.owner
                    {
                        return ui.changes.clear_bulk();
                    }
                    false
                }
            });
    let status = ui.requests.slot(Lane::Changes);
    if ui.changes.truncated {
        body = body.child(theme::note(
            t("backgroundProcessOutputDialog.truncatedNotice"),
            "status",
        ));
    } else if ui.changes.count() == 0
        && (ui.loading() || ui.changes.ready() && status.error.is_none())
    {
        let (key, label) = if ui.loading() {
            ("git-changes-loading", "instanceInfo.loading")
        } else {
            ("git-changes-empty", "instanceShell.gitChanges.empty")
        };
        body = body.child(theme::note(t(label), "status").key(key));
    }
    for (pos, section) in SECTIONS.iter().copied().enumerate() {
        let last = pos + 1 == SECTIONS.len();
        let i = changes::index(section);
        let count = ui.changes.section(section).count();
        let open = ui.changes.open[i];
        let name = section_label(section);
        let mut group = theme::section(last)
            .key(section.key())
            .role("group")
            .label(name)
            .on_drawn_layout_tx(action(s, move |s, bounds, _| {
                if let Some(ui) = &mut s.git.owner {
                    ui.zones[i] = bounds;
                }
            }))
            .child(
                theme::change_section_button(
                    name,
                    count,
                    open,
                    handler(s, move |ui, _| ui.changes.open[i] = !ui.changes.open[i]),
                )
                .key(format!("git-section-{}", section.key())),
            );
        if open {
            if section == Section::Staged {
                group = group.child(commit_box(s, ui));
            } else if let Some(bulk) = section_bulk_action(s, ui, section) {
                group = group.child(theme::bulk_action_box().child(bulk));
            }
            let mut visible = 0;
            let mut files = theme::file_listbox(name, true);
            for entry in ui.changes.visible(section) {
                visible += 1;
                files = files.child(file_row(s, ui, entry, width, overlay));
            }
            if visible != 0 {
                group = group.child(files);
            }
            let hidden = count - visible;
            if hidden > 0 {
                let label = numbered(
                    if hidden == 1 {
                        "instanceShell.gitChanges.hiddenRows.one"
                    } else {
                        "instanceShell.gitChanges.hiddenRows.other"
                    },
                    hidden,
                );
                group = group.child(
                    rune_theme_codenomad::card::Card::inset()
                        .key(format!("git-hidden-{}", section.key()))
                        .no_gap()
                        .child(
                            layout::action_row().child(theme::count(label)).child(
                                button(
                                    s,
                                    numbered(
                                        "instanceShell.gitChanges.hiddenRows.show",
                                        hidden.min(changes::ROW_LIMIT),
                                    ),
                                    Neutral,
                                    false,
                                    move |ui, tx| {
                                        if let Some(first) = ui.changes.show_more(section) {
                                            tx.focus(first.key(), tx.focus_visible());
                                        }
                                    },
                                )
                                .key(format!("git-reveal-{}", section.key())),
                            ),
                        )
                        .build(),
                );
            }
        }
        body = body.child(group);
    }
    files_panel::viewport(body, scroll_panel)
}

fn section_bulk_action(s: &State, ui: &Ui, section: Section) -> Option<El> {
    let actions = ui.changes.action_rows(section);
    let first = actions.first()?;
    let target = first.id.clone();
    let (action_label, path) = if actions.len() > 1 {
        (
            numbered(
                if section == Section::Staged {
                    "instanceShell.gitChanges.actions.unstageSelected"
                } else {
                    "instanceShell.gitChanges.actions.stageSelected"
                },
                actions.len(),
            ),
            None,
        )
    } else {
        (
            stage_label(section).to_owned(),
            Some(first.id.path.as_str()),
        )
    };
    let help = actions
        .iter()
        .map(|row| row.id.path.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    Some(
        theme::stage_action_button(
            action_label,
            path,
            Some(help),
            !ui.can_change_index(),
            handler(s, move |ui, tx| ui.move_paths(&target, tx.focused())),
        )
        .key(format!("git-bulk-{}", section.key())),
    )
}

fn commit_box(s: &State, ui: &Ui) -> El {
    let mut group = theme::commit_box()
        .key("git-commit-box")
        .role("group")
        .label(t("gitPanel.actions"));
    if let Some(stage_btn) = section_bulk_action(s, ui, Section::Staged) {
        group = group.child(stage_btn);
    }
    if ui.changes.section(Section::Staged).count() > 0 || ui.changes.amend {
        let amend_label = match ui.amend_target() {
            Some((head, branch)) => {
                let short: String = head.chars().take(7).collect();
                format!(
                    "{} · {} · {}",
                    t("missions.models.replace"),
                    branch,
                    catalogue::format(
                        locale(),
                        "instanceServiceStatus.plugins.sources.commit",
                        &[("commit", short.as_str())],
                    )
                )
            }
            None => t("missions.models.replace").to_owned(),
        };
        let amend_disabled = if ui.changes.amend {
            !ui.can_change_index()
        } else {
            !ui.can_amend()
        };
        group = group.child(
            rune_theme_codenomad::selection_controls::Checkbox::compact_row(
                amend_label,
                ui.changes.amend,
            )
            .disabled(amend_disabled)
            .on_toggle_tx(handler(s, |ui, _| ui.toggle_amend()))
            .build()
            .key("git-commit-amend"),
        );
    }
    let label = t("instanceShell.gitChanges.commit.placeholder");
    let submit_label = t(if ui.requests.mutation == Some(MutationKind::Commit) {
        "instanceShell.gitChanges.commit.submitting"
    } else if ui.changes.amend {
        "missions.models.replace"
    } else {
        "instanceShell.gitChanges.commit.submit"
    });
    let displayed_amend = ui
        .changes
        .amend
        .then(|| ui.amend_target())
        .flatten()
        .map(|(head, branch)| (head.to_owned(), branch.to_owned()));
    group.child(theme::commit_input(
        &ui.changes.draft,
        label,
        edit(s, |ui| &mut ui.changes.draft),
        submit_label,
        !ui.can_commit(),
        handler(s, move |ui, _| {
            ui.commit(
                displayed_amend
                    .as_ref()
                    .map(|(head, branch)| (head.as_str(), branch.as_str())),
            )
        }),
    ))
}

fn file_row(s: &State, ui: &Ui, entry: &changes::Row, width: f32, overlay: &mut Vec<El>) -> El {
    let id = entry.id.clone();
    let key = id.key();
    let selected = ui.changes.is_selected(&id);
    let selection_id = id.clone();
    let drag_id = id.clone();
    let disabled = ui.backend.session.is_empty();
    let target = Preview::local(entry);
    let active = ui.preview.as_ref() == Some(&target);
    let letter = entry
        .change
        .kind
        .chars()
        .next()
        .map(|ch| ch.to_ascii_uppercase().to_string())
        .unwrap_or_default();
    let path = id.path.clone();
    let (plus, minus) = (entry.change.additions, entry.change.deletions);
    let main = theme::file_item(
        path.clone(),
        letter,
        false,
        Some((plus, minus)),
        path,
        disabled,
        selected,
        true,
        action(s, move |s, mods: rune::Mods, _| {
            if let Some(ui) = &mut s.git.owner {
                ui.changes
                    .select(selection_id.clone(), mods.primary(), mods.shift);
            }
        }),
    )
    .key(&key);
    let main = if !disabled {
        theme::with_file_drop(
            main,
            action(s, move |s, point, tx| {
                if let Some(ui) = &mut s.git.owner {
                    let other = 1 - changes::index(drag_id.section);
                    if inside(point, ui.body_bounds) && inside(point, ui.zones[other]) {
                        ui.move_paths(&drag_id, tx.focused());
                    }
                }
            }),
        )
    } else {
        main
    };
    let stage = format!("{} · {}", stage_label(id.section), id.path);
    let discard = format!("{} · {}", discard_label(), id.path);
    let action_id = id.clone();
    let action = run(s, move |s, tx| {
        if let Some(ui) = &mut s.git.owner {
            ui.move_paths(&action_id, tx.focused());
        }
    });
    let discard_id = id.clone();
    let discard_action = run(s, move |s, tx| {
        if let Some(ui) = &mut s.git.owner {
            ui.request_discard(&discard_id, tx.focused());
        }
    });
    let compact = theme::compact_file_actions(width, &id.path, Some((plus, minus)));
    let mut actions = theme::file_row_actions(
        reveal_row_actions_at_rest(s) || active || ui.open_menu.as_ref() == Some(&id),
    )
    .key(id.action_key("actions"))
    .child(preview_button(
        s,
        &id.action_key("preview"),
        target,
        disabled,
        active,
    ));
    if !compact {
        let inline_id = id.clone();
        let inline_action = run(s, move |s, tx| {
            if let Some(ui) = &mut s.git.owner {
                ui.move_paths(&inline_id, tx.focused());
            }
        });
        actions = actions.child(icon(
            &id.action_key("stage"),
            if id.section == Section::Staged {
                &theme::MINUS
            } else {
                &theme::PLUS
            },
            stage.clone(),
            !ui.can_change_index(),
            None,
            inline_action,
        ));
    }
    let (trigger, menu) = menu::control(ui, &id, width, &stage, action, &discard, discard_action);
    overlay.extend(menu);
    actions = actions.child(trigger);
    theme::file_row(selected)
        .key(id.action_key("container"))
        .child(main)
        .child(actions)
}

fn inside([x, y]: [f32; 2], [left, top, w, h]: [f32; 4]) -> bool {
    x >= left && x < left + w && y >= top && y < top + h
}

fn discard_label() -> &'static str {
    t("instanceShell.gitChanges.discard.title")
}

fn stage_label(section: Section) -> &'static str {
    t(if section == Section::Staged {
        "instanceShell.gitChanges.actions.unstage"
    } else {
        "instanceShell.gitChanges.actions.stage"
    })
}
