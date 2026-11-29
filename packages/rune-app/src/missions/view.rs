use super::{
    calendars::summary as cal_summary,
    directory::{Kind, Panel, title},
    reader::ReaderTarget,
    task_rows::OpenTask,
};
use crate::strings::{locale, t};
use codenomad_client::missions::{ActorState, CalendarView, RunState, Status, Summary, Template};
use rune::{El, Tx, edit::TextEdit, text};
use rune_theme_codenomad::{
    Space, TextRole, catalogue, field_kit,
    git_panel::{self as theme, ButtonLook::Flat},
    layout::{self, Layout},
    missions::{self as mtheme, CalloutTone, StatusTone},
    shell,
};
use std::{collections::HashSet, rc::Rc};

type Owner<S> = fn(&mut S) -> (Option<&mut Panel>, &mut TextEdit);

pub(super) struct Scoped<S> {
    owner: Owner<S>,
    scope: std::rc::Rc<()>,
}

impl<S> Clone for Scoped<S> {
    fn clone(&self) -> Self {
        Self {
            owner: self.owner,
            scope: self.scope.clone(),
        }
    }
}

impl<S> Scoped<S> {
    pub(super) fn get<'a>(&self, state: &'a mut S) -> (Option<&'a mut Panel>, &'a mut TextEdit) {
        let (panel, fallback) = (self.owner)(state);
        (
            panel.filter(|panel| std::rc::Rc::ptr_eq(&panel.scope, &self.scope)),
            fallback,
        )
    }
}

/// Panel content only. The Shell owns its occurrence, visibility and mounting.
#[cfg(test)]
pub(crate) fn panel<S: 'static>(ui: &Panel, owner: Owner<S>) -> El {
    panel_body(ui, owner, rune::el(), None, |_, _| {})
}

pub(crate) fn panel_body<S: 'static>(
    ui: &Panel,
    owner: Owner<S>,
    actions: El,
    open_task: Option<OpenTask<S>>,
    on_reader_open: fn(&mut S, &mut Tx),
) -> El {
    let heading = t("missions.control.mapLabel");
    let search = t("missionsPanel.picker.search");
    let partial = ui.has_more(Kind::Summaries);
    let scoped = Scoped {
        owner,
        scope: ui.scope.clone(),
    };
    let mut actions = Some(actions);
    let mut list = mtheme::column().role("list").label(heading);
    let mut shown = false;
    let mut selected_mounted = false;
    for item in ui.shown_rows() {
        shown = true;
        let id = item.id.clone();
        let expand_id = item.id.clone();
        let raw_name = title(item);
        let compact_name = single_line_title(raw_name);
        let name = compact_name.as_ref();
        let selected = ui.selected.as_deref() == Some(&id);
        let (_mark, row_status, row_tone, row_flag, programming) = mission_row_state(ui, item);
        let leaf = item.task_count == Some(0) && programming.is_none();
        let expanded = ui.is_mission_expanded(&id);
        let scoped_row = scoped.clone();
        let scoped_expand = scoped.clone();
        let chevron = (!leaf).then(|| {
            let chevron_label = t(if expanded {
                "missionsPanel.row.collapse"
            } else {
                "missionsPanel.row.expand"
            });
            mtheme::row_chevron(expanded, chevron_label, move |state, tx| {
                if let Some(panel) = scoped_expand.get(state).0 {
                    panel.toggle_mission_expanded(&expand_id);
                    tx.instant();
                }
            })
            .key(format!("mission-row-expand-{}", item.id))
        });
        let desc = row_description(row_status, item, programming);
        let tooltip = format!("{name} — {desc}");
        list = list.child(mtheme::mission_row(
            format!("mission-row-container-{}", item.id),
            format!("mission-row-{}", item.id),
            selected,
            chevron,
            row_flag,
            name,
            row_status,
            &desc,
            &tooltip,
            row_tone,
            selected,
            None,
            move |state, tx| {
                if let Some(panel) = scoped_row.get(state).0 {
                    panel.select(&id);
                    tx.instant();
                }
            },
        ));
        if selected
            && (expanded || leaf)
            && let Some(actions) = actions.take()
        {
            selected_mounted = true;
            list = list.child(mtheme::selected_detail_shell().child(detail(
                ui,
                scoped.clone(),
                actions,
                open_task.clone(),
                on_reader_open,
            )));
        }
    }
    let mut body = theme::scroll();
    if let Some(editor_el) = super::one_time_view::view(ui, scoped.clone(), on_reader_open) {
        body = body.child(editor_el);
    }
    body = body.child(list);
    if ui.covered(Kind::Summaries) && !shown {
        let empty = if ui.summaries.is_empty() {
            mtheme::empty_state(
                t("missions.control.empty.title"),
                Some(t("missions.control.empty.detail")),
            )
        } else {
            mtheme::empty_state(t("missionsPanel.picker.noMatch"), None)
        };
        body = body.child(empty);
    }
    body = body.child(page_footer(ui, scoped.clone(), Kind::Summaries));
    // Selected mission pinned off-page still shows its detail below the loaded page.
    let selected_on_page = ui
        .selected
        .as_deref()
        .is_some_and(|sel| ui.shown_rows().any(|row| row.id == sel));
    if !selected_on_page
        && !selected_mounted
        && ui.selected.is_some()
        && let Some(actions) = actions.take()
    {
        body = body.child(mtheme::selected_detail_shell().child(detail(
            ui,
            scoped.clone(),
            actions,
            open_task.clone(),
            on_reader_open,
        )));
    }
    body = body.child(super::calendars::view(
        ui,
        scoped.clone(),
        open_task.clone(),
    ));
    // Mirrors MissionControl.tsx (`cleanupPending`): only pending cleanups belong in the
    // right panel; settled cleanup history stays in the overview reader.
    let pending_cleanups: Vec<_> = ui
        .cleanups
        .iter()
        .filter(|cleanup| cleanup.pending > 0 || cleanup.document_pending == Some(true))
        .collect();
    if !pending_cleanups.is_empty() {
        let mut cleanups = mtheme::section_band()
            .role("region")
            .label(t("missions.progress.cleanupHistory"))
            .child(shell::panel_title(t("missions.progress.cleanupHistory")).role("heading"));
        for cleanup in &pending_cleanups {
            let counts = catalogue::format(
                locale(),
                "missions.cleanup.counts",
                &[
                    ("removed", &cleanup.removed.to_string()),
                    ("retained", &cleanup.retained.to_string()),
                    ("pending", &cleanup.pending.to_string()),
                ],
            );
            let mut row = mtheme::inset_box()
                .key(format!(
                    "mission-cleanup-{}-{}",
                    cleanup.mission_id, cleanup.deletion_id
                ))
                .child(
                    text(&cleanup.objective)
                        .text_role(TextRole::Small)
                        .wrap_anywhere(),
                )
                .child(text(&counts).text_role(TextRole::Small).wrap_anywhere());
            if cleanup.document_pending == Some(true) {
                row = row.child(mtheme::callout(
                    t("missions.cleanup.documentPending"),
                    CalloutTone::Info,
                    "status",
                ));
            }
            let retry_owner = scoped.clone();
            let retry_item = (**cleanup).clone();
            row = row.child(
                layout::action_row().child(
                    theme::button(
                        t("missionsPanel.reader.retry"),
                        Flat,
                        ui.one_time.busy,
                        move |state, tx| {
                            if let Some(panel) = retry_owner.get(state).0 {
                                panel.retry_cleanup(&retry_item);
                                tx.instant();
                            }
                        },
                    )
                    .key(format!(
                        "mission-cleanup-retry-{}-{}",
                        cleanup.mission_id, cleanup.deletion_id
                    )),
                ),
            );
            cleanups = cleanups.child(row);
        }
        body = body.child(cleanups);
    }
    if !pending_cleanups.is_empty()
        || ui.failed(Kind::Cleanups)
        || (ui.busy(Kind::Cleanups) && !ui.busy(Kind::Summaries))
    {
        body = body.child(page_footer(ui, scoped.clone(), Kind::Cleanups));
    }
    let refresh = scoped.clone();
    let toolbar_scoped = scoped.clone();
    let mut field = layout::hinted_field(&ui.filter, search)
        .label(search)
        .input_mode(rune::InputMode::Search);
    if partial {
        field = field.description(t("missionsPanel.pages.searchLoaded"));
    }
    let search_scoped = scoped.clone();
    let field = field
        .on_edit(move |s: &mut S| {
            let (panel, fallback) = search_scoped.get(s);
            panel.map_or(fallback, |panel| &mut panel.filter)
        })
        .build(&field_kit(layout::dark()))
        .key("missions-search");
    let field = if partial {
        field.help(t("missionsPanel.pages.searchLoaded"))
    } else {
        field
    };
    let create_scoped = scoped.clone();
    let create_btn = theme::icon_button(
        &mtheme::PLUS,
        t("missions.control.create"),
        ui.one_time.busy || ui.one_time.is_open(),
        None,
        move |s, tx| {
            if let Some(panel) = create_scoped.get(s).0 {
                panel.open_create_mission();
                tx.instant();
            }
        },
    )
    .key("missions-create");
    let refresh_btn = theme::icon_button(
        &mtheme::REFRESH_CW,
        t("missions.control.refresh"),
        false,
        None,
        move |s, tx| {
            if let Some(panel) = refresh.get(s).0 {
                panel.refresh();
                tx.instant();
            }
        },
    )
    .key("missions-refresh");
    let toolbar_open = open_task.clone();
    let selection_toolbar = if let Some(selected_id) = ui.selected.clone() {
        let active_eye = ui.reader.is_overview_open(&selected_id);
        let overview_id = selected_id.clone();
        let overview_scoped = toolbar_scoped.clone();
        let overview_btn = mtheme::toolbar_icon_button(
            &mtheme::EYE,
            t("missionsPanel.overview"),
            mtheme::ActionTone::Neutral,
            false,
            false,
            Some(active_eye),
            move |state, tx| {
                if let Some(panel) = overview_scoped.get(state).0 {
                    let trigger = "mission-toolbar-overview";
                    if panel.toggle_overview(&overview_id) {
                        panel
                            .reader
                            .set_return_focus(tx.focused().unwrap_or(trigger).to_owned());
                        on_reader_open(state, tx);
                        tx.focus("mission-reader-close", tx.focus_visible());
                    } else if let Some(back) = panel.reader.take_return_focus() {
                        tx.focus(back, tx.focus_visible());
                    }
                    tx.instant();
                }
            },
        )
        .key("mission-toolbar-overview");
        let mut bar =
            mtheme::selection_toolbar(t("missionsPanel.picker.actions")).child(overview_btn);
        if let Some(open) = toolbar_open
            && let Some(coord) = ui
                .summaries
                .iter()
                .find(|row| Some(row.id.as_str()) == ui.selected.as_deref())
                .map(|row| row.coordinator_session_id.clone())
                .filter(|id| !id.is_empty())
        {
            bar = bar.child(
                mtheme::toolbar_icon_button(
                    &mtheme::CONVERSATION,
                    t("missionsPanel.action.openConversation"),
                    mtheme::ActionTone::Neutral,
                    false,
                    false,
                    None,
                    move |state, tx| {
                        open(state, coord.clone(), tx);
                        tx.instant();
                    },
                )
                .key("mission-toolbar-open-conversation"),
            );
        }
        let selected_active = ui
            .summaries
            .iter()
            .find(|row| row.id == selected_id)
            .is_some_and(|row| row.status == Status::Active);
        let edit_id = selected_id.clone();
        let edit_scoped = toolbar_scoped.clone();
        bar = bar.child(
            mtheme::toolbar_icon_button(
                &mtheme::PENCIL,
                t("missionsPanel.picker.edit"),
                mtheme::ActionTone::Neutral,
                ui.one_time.busy || ui.one_time.is_open() || !selected_active,
                false,
                None,
                move |state, tx| {
                    if let Some(panel) = edit_scoped.get(state).0 {
                        panel.open_edit_mission(&edit_id);
                        tx.instant();
                    }
                },
            )
            .key("mission-toolbar-edit"),
        );
        let delete_id = selected_id;
        bar = bar.child(
            mtheme::toolbar_icon_button(
                &mtheme::TRASH,
                t("missionsPanel.picker.delete"),
                mtheme::ActionTone::Danger,
                ui.one_time.busy || ui.one_time.is_open(),
                false,
                None,
                move |state, tx| {
                    if let Some(panel) = toolbar_scoped.get(state).0 {
                        panel.open_delete_mission(&delete_id);
                        tx.instant();
                    }
                },
            )
            .key("mission-toolbar-delete"),
        );
        bar
    } else {
        mtheme::idle_action_bar::<S>(
            t("missionsPanel.picker.actions"),
            t("missionsPanel.action.start"),
            t("missions.control.run.stop"),
            t("missionsPanel.overview"),
            t("missionsPanel.action.openConversation"),
            t("missionsPanel.action.requestUpdate"),
        )
    };
    let count_label = (!ui.summaries.is_empty()).then(|| ui.summaries.len().to_string());
    mtheme::panel()
        .key("missions-panel")
        .role("region")
        .label(heading)
        .child(mtheme::header_band(
            heading,
            count_label.as_deref(),
            create_btn,
            refresh_btn,
            selection_toolbar,
            field,
        ))
        .child(body)
}

fn page_footer<S: 'static>(ui: &Panel, owner: Scoped<S>, kind: Kind) -> El {
    let mut footer = mtheme::column();
    if ui.busy(kind) && !(kind == Kind::Cleanups && ui.busy(Kind::Summaries)) {
        footer = footer.child(theme::note(t("missions.control.loading"), "status"));
    } else if ui.failed(kind) {
        footer = footer
            .child(mtheme::callout(
                t("missionsPanel.pages.failed"),
                CalloutTone::Danger,
                "alert",
            ))
            .child(layout::action_row().pad(Space::Sm).child(theme::button(
                t("missionsPanel.reader.retry"),
                Flat,
                false,
                move |s, tx| {
                    if let Some(panel) = owner.get(s).0 {
                        panel.more(kind);
                        tx.instant();
                    }
                },
            )));
    } else if ui.has_more(kind) {
        footer = footer.child(layout::action_row().pad(Space::Sm).child(theme::button(
            t("missionsPanel.pages.more"),
            Flat,
            false,
            move |s, tx| {
                if let Some(panel) = owner.get(s).0 {
                    panel.more(kind);
                    tx.instant();
                }
            },
        )));
    }
    footer
}

fn detail<S: 'static>(
    ui: &Panel,
    owner: Scoped<S>,
    actions: El,
    open_task: Option<OpenTask<S>>,
    on_reader_open: fn(&mut S, &mut Tx),
) -> El {
    let detail = &ui.detail;
    let mut result = mtheme::column()
        .key("mission-detail")
        .role("region")
        .label(t("missions.control.overview"));
    if let Some(snapshot) = &detail.snapshot {
        let header = &snapshot.header.root;
        if !header.excerpt.is_empty() {
            result = result.description(&header.excerpt);
        }
        let pb_tpl = header.template();
        let pb_mode = header
            .task_mode()
            .unwrap_or(codenomad_client::missions::TaskMode::Native);
        let pb_owner = owner.clone();
        let pb_name = template_label(pb_tpl);
        let pb_tooltip =
            catalogue::format(locale(), "missions.playbook.title", &[("name", pb_name)]);
        let template_chip = mtheme::playbook_chip(pb_name, &pb_tooltip, move |state, tx| {
            if let Some(panel) = pb_owner.get(state).0 {
                panel.open_playbook(pb_tpl, pb_mode, "mission-detail-playbook");
                on_reader_open(state, tx);
                tx.focus("mission-reader-close", tx.focus_visible());
                tx.instant();
            }
        })
        .key("mission-detail-playbook");
        result = result.child(mtheme::detail_bar(template_chip, actions, None));
        if let Some(calendar) = ui
            .calendars
            .entries
            .iter()
            .find(|cal| cal.current_mission_id() == Some(header.id.as_str()))
        {
            result = result.child(inline_programming_summary(calendar));
        }
        if let Some(attention) = &snapshot.header.tasks.page.attention {
            let (remaining, exact) = snapshot.attention_remaining();
            let counts = &attention.counts;
            if remaining > 0 {
                let count = remaining.to_string();
                let label = if exact {
                    catalogue::format(
                        locale(),
                        if remaining == 1 {
                            "missionsPanel.tasks.attention.one"
                        } else {
                            "missionsPanel.tasks.attention.other"
                        },
                        &[("count", &count)],
                    )
                } else {
                    t("missionsPanel.tasks.attention.show").into()
                };
                let help = catalogue::format(
                    locale(),
                    "missionsPanel.tasks.attention.counts",
                    &[
                        ("blocked", &counts.blocked.to_string()),
                        ("failed", &counts.failed.to_string()),
                        ("recovery", &counts.recovery.to_string()),
                        ("notifications", &counts.notifications.to_string()),
                    ],
                );
                let attention_owner = owner.clone();
                result = result.child(
                    mtheme::action_bar().child(
                        theme::button(
                            &label,
                            Flat,
                            detail.busy() || detail.failed,
                            move |s, tx| {
                                if let Some(panel) = attention_owner.get(s).0 {
                                    panel.detail.attention();
                                    tx.instant();
                                }
                            },
                        )
                        .key("mission-attention-more")
                        .help(&help)
                        .description(help),
                    ),
                );
            }
        }
        let open_task_id = match ui.reader.target() {
            Some(ReaderTarget::Task {
                mission_id,
                task_id,
                ..
            }) if mission_id == &header.id => Some(task_id.clone()),
            _ => None,
        };
        let task_owner = owner.clone();
        let mission_id = header.id.clone();
        let on_open: super::task_rows::TaskOpen<S> = Rc::new(
            move |s: &mut S, task_id: String, task_key: String, tx: &mut Tx| {
                if let Some(panel) = task_owner.get(s).0 {
                    let eye_key = format!("mission-task-eye-{task_id}");
                    if panel.toggle_task(&mission_id, &task_id, &task_key) {
                        panel
                            .reader
                            .set_return_focus(tx.focused().unwrap_or(&eye_key).to_owned());
                        on_reader_open(s, tx);
                        tx.focus("mission-reader-close", tx.focus_visible());
                    } else if let Some(back) = panel.reader.take_return_focus() {
                        tx.focus(back, tx.focus_visible());
                    }
                    tx.instant();
                }
            },
        );
        let expand_owner = owner.clone();
        let on_toggle_expand: super::task_rows::ToggleExpand<S> =
            Rc::new(move |s: &mut S, task_id: String, tx: &mut Tx| {
                if let Some(panel) = expand_owner.get(s).0 {
                    panel.toggle_task_expanded(&task_id);
                    tx.instant();
                }
            });
        if !snapshot.tasks.is_empty() {
            let list_owner = owner.clone();
            let graph_owner = owner.clone();
            let graph_active = ui.task_view == super::graph::TaskViewMode::Graph;
            result = result.child(mtheme::task_view_toggle(
                t("missionsPanel.tasks"),
                t("missionsPanel.tasks"),
                t("missions.playbook.steps"),
                graph_active,
                move |s, tx| {
                    if let Some(panel) = list_owner.get(s).0 {
                        panel.set_task_view(super::graph::TaskViewMode::List);
                        tx.instant();
                    }
                },
                move |s, tx| {
                    if let Some(panel) = graph_owner.get(s).0 {
                        panel.set_task_view(super::graph::TaskViewMode::Graph);
                        tx.instant();
                    }
                },
            ));
        }
        if ui.task_view == super::graph::TaskViewMode::Graph && !snapshot.tasks.is_empty() {
            let actors = ui.observation.current_actors();
            let activities = ui.observation.actor_states();
            let graph = super::graph::build_graph(
                &snapshot.tasks,
                snapshot.header.root.coordinator_session_id(),
                &actors,
                Some(&activities),
            );
            result = result.child(super::graph::render_graph::<S>(
                &graph,
                open_task_id.as_deref(),
                Some(on_open),
                open_task,
            ));
        } else {
            let expanded: Rc<HashSet<String>> = Rc::new(ui.expanded_tasks.clone());
            let conversation = open_task.map(|open| {
                (
                    snapshot.header.root.coordinator_session_id().to_owned(),
                    ui.observation.current_actors(),
                    open,
                )
            });
            result = result.child(snapshot.tasks.view_with_expandable::<S>(
                open_task_id,
                Some(on_open),
                conversation,
                Some(expanded),
                Some(on_toggle_expand),
            ));
        }
    }
    if detail.busy() || detail.snapshot.is_none() && !detail.failed {
        result = result.child(theme::note(t("missions.control.loading"), "status"));
    } else if detail.failed {
        result = result
            .child(mtheme::callout(
                t("missionsPanel.pages.failed"),
                CalloutTone::Danger,
                "alert",
            ))
            .child(
                mtheme::action_bar().child(
                    theme::button(
                        t("missionsPanel.reader.retry"),
                        Flat,
                        false,
                        move |s, tx| {
                            if let Some(panel) = owner.get(s).0 {
                                panel.detail.retry();
                                tx.instant();
                            }
                        },
                    )
                    .key("mission-detail-retry"),
                ),
            );
    } else if detail
        .snapshot
        .as_ref()
        .is_some_and(|s| s.end < s.header.tasks.page.total)
    {
        result = result.child(
            mtheme::action_bar().child(
                theme::button(t("missionsPanel.pages.more"), Flat, false, move |s, tx| {
                    if let Some(panel) = owner.get(s).0 {
                        panel.detail.more();
                        tx.instant();
                    }
                })
                .key("mission-tasks-more"),
            ),
        );
    }
    result
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MissionMark {
    Permission,
    Interrupted,
    Working,
    Paused,
    Prepared,
    Waiting,
    Idle,
}

fn mission_row_state<'a>(
    ui: &'a Panel,
    item: &Summary,
) -> (
    MissionMark,
    &'static str,
    StatusTone,
    &'static mtheme::Glyph,
    Option<&'a CalendarView>,
) {
    let activity = ui.row_activity(item);
    let launch_mark = if activity.is_some_and(|a| a.has_permission) {
        MissionMark::Permission
    } else {
        let run = item.run_state.unwrap_or(RunState::Running);
        match item.status {
            Status::Failed => {
                if run == RunState::Running {
                    MissionMark::Interrupted
                } else {
                    MissionMark::Idle
                }
            }
            Status::Completed | Status::Stopped => MissionMark::Idle,
            Status::Active => match run {
                RunState::Paused => MissionMark::Paused,
                RunState::Prepared => MissionMark::Prepared,
                RunState::Stopped => MissionMark::Idle,
                RunState::Running => {
                    if activity.is_some_and(|a| a.has_working) {
                        MissionMark::Working
                    } else if activity.and_then(|a| a.coordinator_state)
                        == Some(ActorState::IdleWithoutReport)
                    {
                        MissionMark::Interrupted
                    } else {
                        MissionMark::Idle
                    }
                }
            },
        }
    };
    let programming = ui
        .calendars
        .entries
        .iter()
        .find(|cal| cal.current_mission_id() == Some(item.id.as_str()));
    let between = item.status != Status::Active || item.run_state == Some(RunState::Prepared);
    let mark = if let Some(cal) = programming {
        if !between || !matches!(launch_mark, MissionMark::Idle | MissionMark::Prepared) {
            launch_mark
        } else if cal.paused {
            MissionMark::Paused
        } else if cal_summary::next_due_millis(cal).is_some() {
            MissionMark::Waiting
        } else {
            launch_mark
        }
    } else {
        launch_mark
    };
    let state_text = if mark != launch_mark {
        t(if mark == MissionMark::Waiting {
            "missionsPanel.state.waiting"
        } else {
            "missions.scheduleList.state.paused"
        })
    } else if item.status == Status::Active
        && matches!(item.run_state, Some(RunState::Prepared | RunState::Paused))
    {
        t(match item.run_state {
            Some(RunState::Prepared) => "missions.control.run.prepared",
            _ => "missions.control.run.paused",
        })
    } else if item.status == Status::Active && mark == MissionMark::Interrupted {
        t("missionsPanel.state.interrupted")
    } else if item.status == Status::Active {
        t("missionsPanel.state.inProgress")
    } else {
        status(item.status, item.run_state)
    };
    let tone = match mark {
        MissionMark::Permission => StatusTone::Blocked,
        MissionMark::Interrupted | MissionMark::Paused => StatusTone::Paused,
        MissionMark::Working => StatusTone::Running,
        MissionMark::Prepared | MissionMark::Waiting => StatusTone::Prepared,
        MissionMark::Idle => StatusTone::Idle,
    };
    let glyph = match mark {
        MissionMark::Paused => &mtheme::PAUSE,
        MissionMark::Waiting => &mtheme::HOURGLASS,
        MissionMark::Interrupted => &mtheme::ALERT_TRIANGLE,
        _ => &mtheme::FLAG,
    };
    (mark, state_text, tone, glyph, programming)
}

fn single_line_title(raw: &str) -> std::borrow::Cow<'_, str> {
    if !raw.contains(['\n', '\r', '\t']) {
        return std::borrow::Cow::Borrowed(raw.trim());
    }
    std::borrow::Cow::Owned(raw.split_whitespace().collect::<Vec<_>>().join(" "))
}

fn row_description(row_status: &str, item: &Summary, programming: Option<&CalendarView>) -> String {
    let loc = locale();
    let mut parts = vec![row_status.to_owned()];
    if let Some(cal) = programming {
        if let Some(policy) = cal.launch_policy() {
            let criteria = cal_summary::describe_criteria(policy, loc).join("; ");
            if !criteria.is_empty() {
                parts.push(criteria);
            }
        }
        if cal.paused {
            let paused = t("missions.scheduleList.state.paused");
            if row_status != paused {
                parts.push(paused.to_owned());
            }
        } else {
            let zone = cal_summary::primary_zone(cal);
            let next_label = t(cal_summary::next_due_label_key(cal));
            let next_val = cal_summary::next_due_millis(cal)
                .map(|ms| cal_summary::format_epoch_ms(ms, loc, zone))
                .unwrap_or_else(|| t("missions.scheduleList.none").to_owned());
            parts.push(format!("{next_label} · {next_val}"));
        }
    }
    if item.updated_at > 0.0 && item.updated_at.is_finite() {
        let local_zone = cal_summary::local_timezone();
        let stamp = cal_summary::format_epoch_ms(item.updated_at as u64, loc, &local_zone);
        if !stamp.is_empty() {
            parts.push(stamp);
        }
    }
    parts.join(" · ")
}

fn inline_programming_summary(calendar: &CalendarView) -> El {
    let loc = locale();
    let zone = cal_summary::primary_zone(calendar);
    let mut box_el = mtheme::inset_box().key(format!("mission-programming-{}", calendar.id));
    if let Some(policy) = calendar.launch_policy() {
        for line in cal_summary::describe_criteria(policy, loc) {
            box_el = box_el.child(text(line).text_role(TextRole::Small).wrap_anywhere());
        }
    }
    let next_label = t(cal_summary::next_due_label_key(calendar));
    let next_val = cal_summary::next_due_millis(calendar)
        .map(|ms| cal_summary::format_epoch_ms(ms, loc, zone))
        .unwrap_or_else(|| t("missions.scheduleList.none").to_owned());
    box_el.child(
        text(format!("{next_label} · {next_val}"))
            .text_role(TextRole::Small)
            .wrap_anywhere(),
    )
}

pub(super) fn mission_status_and_tone(
    ui: &Panel,
    id: &str,
    fallback_status: Status,
    fallback_run_state: Option<RunState>,
) -> (&'static str, StatusTone) {
    if let Some(item) = ui.summaries.iter().find(|row| row.id == id) {
        let (_, text, tone, _, _) = mission_row_state(ui, item);
        return (text, tone);
    }
    (
        status(fallback_status, fallback_run_state),
        status_tone(fallback_status, fallback_run_state),
    )
}

pub(super) fn status(status: Status, run_state: Option<RunState>) -> &'static str {
    t(match (status, run_state) {
        (Status::Completed, _) => "missions.control.status.completed",
        (Status::Failed, _) => "missions.control.status.failed",
        (Status::Stopped, _) => "missions.control.status.stopped",
        (Status::Active, Some(RunState::Prepared)) => "missions.control.run.prepared",
        (Status::Active, Some(RunState::Paused)) => "missions.control.run.paused",
        (Status::Active, Some(RunState::Stopped)) => "missions.control.status.stopped",
        (Status::Active, _) => "missionsPanel.state.inProgress",
    })
}

pub(super) fn status_tone(status: Status, run_state: Option<RunState>) -> StatusTone {
    match (status, run_state) {
        (Status::Completed, _) => StatusTone::Completed,
        (Status::Failed, _) => StatusTone::Failed,
        (Status::Stopped, _) | (Status::Active, Some(RunState::Stopped)) => StatusTone::Stopped,
        (Status::Active, Some(RunState::Prepared)) => StatusTone::Prepared,
        (Status::Active, Some(RunState::Paused)) => StatusTone::Paused,
        (Status::Active, _) => StatusTone::Running,
    }
}

pub(super) fn template_label(template: Template) -> &'static str {
    t(cal_summary::template_label_key(template))
}
