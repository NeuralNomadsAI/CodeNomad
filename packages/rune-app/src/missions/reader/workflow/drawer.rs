//! Responsive `SplitPane` inspector drawer for Root, Task, Loop, and SubMission selections.
use super::{
    super::{
        super::{
            detail::Snapshot,
            directory::Panel,
            graph::{classify_row_state, is_retired, state_label, state_tone},
            questions::OpenQuestion,
            task_rows::{OpenTask, task_conversation_with_actors, title as task_title},
            view::{mission_status_and_tone, template_label},
        },
        current_task_report, overview_view,
        task_meta::format_role_model,
        task_view,
        view::Scoped,
    },
    WorkflowSelection,
    ask::{AskMode, MissionDispatch, render_ask_coordinator},
    step_edit::{is_step_editable, render_step_editor},
};
use crate::strings::{locale, t};
use codenomad_client::missions::{ContentSelector, Header, RunState, Task, TaskStatus};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    button::Button,
    catalogue, feedback,
    layout::Layout,
    missions::{self as mtheme, workflow::workflow_drawer},
};

fn mission_dispatch(root: &Header) -> MissionDispatch {
    if root.has_open_pass() && root.run_state == Some(RunState::Paused) {
        MissionDispatch::PausedOpen {
            mission_id: root.id.clone(),
            revision: root.revision,
        }
    } else if !root.has_open_pass() {
        MissionDispatch::NoOpenPass {
            mission_id: root.id.clone(),
            revision: root.revision,
        }
    } else {
        MissionDispatch::Running
    }
}

fn task_ask_mode(task: &Task, asked: bool) -> AskMode {
    if is_retired(task) {
        return AskMode::Coordinate;
    }
    if task.status == TaskStatus::Blocked || asked {
        AskMode::Unblock
    } else if matches!(task.status, TaskStatus::Completed | TaskStatus::Failed) {
        AskMode::Rerun {
            task_title: task_title(task).to_owned(),
            task_key: task.key.clone(),
        }
    } else {
        AskMode::Coordinate
    }
}

fn answer_button<S: 'static>(
    open: &OpenQuestion<S>,
    request: codenomad_client::missions::RequestIdentity,
    key: &'static str,
) -> El {
    let open = open.clone();
    Button::primary(t("missions.workflow.action.answer"))
        .key(key)
        .on_press_tx(move |s: &mut S, tx| {
            open(s, request.clone(), tx);
            tx.instant();
        })
        .build()
}

pub(in crate::missions::reader) fn render_drawer<S: 'static>(
    panel: &Panel,
    snapshot: &Snapshot,
    mission_id: &str,
    open_conversation: Option<&OpenTask<S>>,
    open_question: Option<&OpenQuestion<S>>,
    scoped: &Scoped<S>,
) -> Option<El> {
    let selection = panel.reader.workflow.selection.as_ref()?;
    let close_owner = scoped.clone();
    let close = move |s: &mut S, tx: &mut Tx| {
        if let Some(p) = close_owner.get(s) {
            p.reader.workflow.close_drawer();
            p.reader.clear_disclosures();
            p.wake();
            tx.instant();
        }
    };
    let close_label = t("missions.control.reader.close");
    match selection {
        WorkflowSelection::Root => {
            let root = &snapshot.header.root;
            let heading = root
                .title
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&root.excerpt);
            let status = mission_status_and_tone(panel, &root.id, root.status, root.run_state);
            let rev = catalogue::format(
                locale(),
                "missions.workflow.revision",
                &[("revision", &root.revision.to_string())],
            );
            let subtitle = format!("{} · {rev}", template_label(root.template()));
            let mut actions = Vec::new();
            if let (Some(open), Some(request)) = (open_question, panel.questions().mission) {
                actions.push(answer_button(
                    open,
                    request,
                    "workflow-drawer-answer-mission",
                ));
            }
            let edit_owner = scoped.clone();
            let edit_id = mission_id.to_owned();
            actions.push(
                Button::secondary(t("missions.control.edit"))
                    .key("workflow-drawer-edit-root")
                    .on_press_tx(move |s: &mut S, tx| {
                        if let Some(p) = edit_owner.get(s) {
                            p.open_edit_mission(&edit_id);
                            p.wake();
                            tx.instant();
                        }
                    })
                    .build(),
            );
            if let Some(open) = open_conversation.cloned() {
                let coord = root.coordinator_session_id().to_owned();
                if codenomad_client::history::valid_id(&coord) && coord != "global" {
                    actions.push(
                        mtheme::reader_open_conversation_button(
                            t("missionsPanel.action.openConversation"),
                            move |s: &mut S, tx| {
                                open(s, coord.clone(), tx);
                                tx.instant();
                            },
                        )
                        .key("workflow-drawer-open-coord"),
                    );
                }
            }
            let mut body = col().full_width().separate(Space::Md);
            if let Some(note) = root.plan_note().filter(|n| !n.reason.trim().is_empty()) {
                body = body.child(feedback::status_note(note.reason.trim()));
            }
            body = overview_view::overview_body(
                body,
                panel,
                snapshot,
                root.project_id(),
                mission_id,
                scoped,
            );
            let root_mode = if root.waiting_input()
                || (root.has_open_pass() && root.run_state == Some(RunState::Paused))
            {
                AskMode::Unblock
            } else {
                AskMode::Coordinate
            };
            if let Some(ask) = render_ask_coordinator(
                panel,
                mission_id,
                root.coordinator_session_id(),
                None,
                root_mode,
                mission_dispatch(root),
                scoped,
            ) {
                body = body.child(ask);
            }
            Some(workflow_drawer(
                if heading.is_empty() {
                    mission_id
                } else {
                    heading
                },
                Some((status.0, status.1)),
                Some(&subtitle),
                actions,
                close_label,
                close,
                body,
            ))
        }
        WorkflowSelection::Task {
            mission_id: target_mid,
            task_key,
        } => {
            let target_snap = if target_mid == mission_id {
                snapshot
            } else {
                panel.reader.workflow.sub_snapshot(target_mid)?
            };
            let task = target_snap.tasks.find_by_key(task_key)?;
            let asked =
                target_mid == mission_id && panel.questions().by_task.contains_key(&task.id);
            let state = classify_row_state(task, asked);
            let status_label = state_label(task, state);
            let status_tone = state_tone(task, state);
            let role_model = format_role_model(task);
            let subtitle = if role_model.is_empty() {
                task.key.clone()
            } else {
                format!("{} · {role_model}", task.key)
            };
            let mut actions = Vec::new();
            if target_mid == mission_id
                && let (Some(open), Some(request)) = (
                    open_question,
                    panel.questions().by_task.get(&task.id).cloned(),
                )
            {
                actions.push(answer_button(open, request, "workflow-drawer-answer-task"));
            }
            let editable = is_step_editable(task);
            let editing = panel
                .reader
                .workflow
                .step_edit
                .is_editing(target_mid, &task.key);
            if editable && !editing {
                let edit_owner = scoped.clone();
                let edit_project = target_snap.header.root.project_id().to_owned();
                let edit_mission = target_mid.clone();
                let edit_key = task.key.clone();
                let edit_revision = target_snap.header.root.revision;
                let edit_title = task.title.clone();
                let edit_role = task.role().to_owned();
                let has_brief = task.body("brief").is_some();
                actions.push(
                    Button::secondary(t("missions.workflow.editStep.action"))
                        .key("workflow-drawer-edit-step")
                        .on_press_tx(move |s: &mut S, tx| {
                            if let Some(p) = edit_owner.get(s) {
                                let live_editable = p
                                    .detail
                                    .snapshot
                                    .as_ref()
                                    .filter(|snap| snap.header.root.id == edit_mission)
                                    .or_else(|| p.reader.workflow.sub_snapshot(&edit_mission))
                                    .and_then(|snap| snap.tasks.find_by_key(&edit_key))
                                    .is_some_and(is_step_editable);
                                if live_editable {
                                    let brief_view = has_brief.then(|| {
                                        let v = p.reader.body_view(
                                            &edit_project,
                                            &edit_mission,
                                            &ContentSelector::task(edit_key.clone(), "brief"),
                                        );
                                        (v.status, v.text.map(str::to_owned))
                                    });
                                    p.reader.workflow.step_edit.open(
                                        &edit_project,
                                        &edit_mission,
                                        edit_revision,
                                        &edit_key,
                                        &edit_title,
                                        &edit_role,
                                        has_brief,
                                        brief_view,
                                    );
                                    p.wake();
                                    tx.instant();
                                }
                            }
                        })
                        .build(),
                );
            }
            if target_mid != mission_id {
                let nav_owner = scoped.clone();
                let child_mid = target_mid.clone();
                actions.push(
                    Button::ghost(t("missions.workflow.subMission.open"))
                        .key("workflow-drawer-open-parent-sub")
                        .on_press_tx(move |s: &mut S, tx| {
                            if let Some(p) = nav_owner.get(s) {
                                p.select_mission(&child_mid);
                                p.reader.show_graph(true);
                                p.sync_workflow_now();
                                p.wake();
                                tx.instant();
                            }
                        })
                        .build(),
                );
            }
            if let Some(open) = open_conversation.cloned() {
                let parent_actors;
                let actors: &std::collections::HashSet<String> = if target_mid == mission_id {
                    parent_actors = panel.detail.current_actors();
                    &parent_actors
                } else {
                    target_snap.actors()
                };
                if let Some(session_id) = task_conversation_with_actors(
                    target_snap.header.root.coordinator_session_id(),
                    actors,
                    task,
                ) {
                    actions.push(
                        mtheme::reader_open_conversation_button(
                            t("missionsPanel.action.openConversation"),
                            move |s: &mut S, tx| {
                                open(s, session_id.clone(), tx);
                                tx.instant();
                            },
                        )
                        .key("workflow-drawer-open-task-conv"),
                    );
                }
            }
            let mut body = col().full_width().separate(Space::Md);
            if editing
                && let Some(editor) =
                    render_step_editor(panel, target_snap.header.root.template(), task, scoped)
            {
                body = body.child(editor);
            }
            body = task_view::task_body(
                body,
                panel,
                target_snap,
                target_snap.header.root.project_id(),
                target_mid,
                task,
                scoped,
            );
            if let Some(ask) = render_ask_coordinator(
                panel,
                target_mid,
                target_snap.header.root.coordinator_session_id(),
                Some(format!("[Task {} ({})]", task_title(task), task.key)),
                task_ask_mode(task, asked),
                mission_dispatch(&target_snap.header.root),
                scoped,
            ) {
                body = body.child(ask);
            }
            Some(workflow_drawer(
                task_title(task),
                Some((status_label.as_ref(), status_tone)),
                Some(&subtitle),
                actions,
                close_label,
                close,
                body,
            ))
        }
        WorkflowSelection::Loop {
            mission_id: target_mid,
            stage,
        } => {
            let target_snap = if target_mid == mission_id {
                snapshot
            } else {
                panel.reader.workflow.sub_snapshot(target_mid)?
            };
            let mut members: Vec<&Task> = target_snap
                .tasks
                .shown()
                .iter()
                .map(std::rc::Rc::as_ref)
                .filter(|task| task.stage() == Some(stage.as_str()))
                .collect();
            members.sort_by_key(|task| (task.round(), task.order));
            let distinct_rounds: std::collections::BTreeSet<u32> =
                members.iter().map(|task| task.round()).collect();
            let round_count = distinct_rounds.len();
            let rounds_key = if round_count == 1 {
                "missions.workflow.loops.rounds.one"
            } else {
                "missions.workflow.loops.rounds.other"
            };
            let subtitle =
                catalogue::format(locale(), rounds_key, &[("count", &round_count.to_string())]);
            let mut body = col().full_width().separate(Space::Xs);
            let questions = (target_mid == mission_id).then(|| panel.questions());
            for task in members {
                let asked = questions
                    .as_ref()
                    .is_some_and(|q| q.by_task.contains_key(&task.id));
                let state = classify_row_state(task, asked);
                let mut row_label = format!(
                    "#{} · {} · {}",
                    task.round(),
                    task_title(task),
                    state_label(task, state)
                );
                if let Some(verdict) = task
                    .verdict()
                    .or_else(|| current_task_report(task).and_then(|r| r.verdict()))
                    .filter(|v| !v.is_empty())
                {
                    row_label.push_str(" · ");
                    row_label.push_str(verdict);
                }
                let owner = scoped.clone();
                let mid = target_mid.clone();
                let tid = task.id.clone();
                let key = task.key.clone();
                let is_sub = task.is_sub_mission();
                let child = task.child_mission_id().map(str::to_owned);
                body = body.child(
                    mtheme::reader_task_link(&row_label, false, move |s: &mut S, tx| {
                        if let Some(p) = owner.get(s) {
                            let next = if is_sub {
                                WorkflowSelection::SubMission {
                                    mission_id: mid.clone(),
                                    step_key: key.clone(),
                                    child_id: child.clone(),
                                }
                            } else {
                                WorkflowSelection::Task {
                                    mission_id: mid.clone(),
                                    task_key: key.clone(),
                                }
                            };
                            p.reader.workflow.set_selection(Some(next));
                            p.reader.workflow.graph_mut().select_node(None);
                            p.reader.clear_disclosures();
                            p.acknowledge_task(&mid, &tid, &key);
                            p.wake();
                            tx.instant();
                        }
                    })
                    .key(format!("workflow-drawer-loop-step-{}", task.key)),
                );
            }
            let loop_mode = if target_snap.header.root.waiting_input() {
                AskMode::Unblock
            } else {
                AskMode::Coordinate
            };
            if let Some(ask) = render_ask_coordinator(
                panel,
                target_mid,
                target_snap.header.root.coordinator_session_id(),
                Some(format!("[Loop {stage}]")),
                loop_mode,
                mission_dispatch(&target_snap.header.root),
                scoped,
            ) {
                body = body.child(ask);
            }
            Some(workflow_drawer(
                stage,
                None,
                Some(&subtitle),
                Vec::<El>::new(),
                close_label,
                close,
                body,
            ))
        }
        WorkflowSelection::SubMission {
            mission_id: target_mid,
            step_key,
            child_id,
        } => {
            let target_snap = if target_mid == mission_id {
                snapshot
            } else {
                panel.reader.workflow.sub_snapshot(target_mid)?
            };
            let task = target_snap.tasks.find_by_key(step_key)?;
            let asked =
                target_mid == mission_id && panel.questions().by_task.contains_key(&task.id);
            let state = classify_row_state(task, asked);
            let status_label = state_label(task, state);
            let status_tone = state_tone(task, state);
            let mut actions = Vec::new();
            if target_mid == mission_id
                && let (Some(open), Some(request)) = (
                    open_question,
                    panel.questions().by_task.get(&task.id).cloned(),
                )
            {
                actions.push(answer_button(open, request, "workflow-drawer-answer-task"));
            }
            let live_child_id = task.child_mission_id().or(child_id.as_deref());
            if let Some(cid) = live_child_id.map(str::to_owned)
                && cid != mission_id
            {
                let node_id = if target_mid == mission_id {
                    super::scene::step_node_id("", step_key)
                } else {
                    super::scene::step_node_id(&format!("sub:{target_mid}:"), step_key)
                };
                if let Some(expanded) = panel.reader.workflow.node_expand_state(&node_id) {
                    let toggle_owner = scoped.clone();
                    let toggle_cid = cid.clone();
                    let root_mid = mission_id.to_owned();
                    actions.push(
                        Button::secondary(t(if expanded {
                            "missions.workflow.subMission.collapse"
                        } else {
                            "missions.workflow.subMission.expand"
                        }))
                        .key("workflow-drawer-sub-toggle")
                        .on_press_tx(move |s: &mut S, tx| {
                            if let Some(p) = toggle_owner.get(s) {
                                if p.reader.workflow.set_sub_expanded(
                                    &toggle_cid,
                                    &root_mid,
                                    !expanded,
                                ) {
                                    p.reader.clear_disclosures();
                                }
                                p.sync_workflow_now();
                                p.wake();
                                tx.instant();
                            }
                        })
                        .build(),
                    );
                }
                let open_owner = scoped.clone();
                actions.push(
                    Button::ghost(t("missions.workflow.subMission.open"))
                        .key("workflow-drawer-sub-open")
                        .on_press_tx(move |s: &mut S, tx| {
                            if let Some(p) = open_owner.get(s) {
                                p.select_mission(&cid);
                                p.reader.show_graph(true);
                                p.sync_workflow_now();
                                p.wake();
                                tx.instant();
                            }
                        })
                        .build(),
                );
            }
            let mut body = col().full_width().separate(Space::Sm);
            if let Some(cid) = live_child_id
                && let Some(row) = panel.summaries.iter().find(|r| r.id == cid)
            {
                let (st_label, st_tone) =
                    mission_status_and_tone(panel, &row.id, row.status, row.run_state);
                body = body.child(mtheme::status_badge(st_label, st_tone));
                if !row.objective.is_empty() {
                    body = body.child(
                        text(&row.objective)
                            .text_role(TextRole::Small)
                            .wrap_anywhere(),
                    );
                }
            }
            body = task_view::task_body(
                body,
                panel,
                target_snap,
                target_snap.header.root.project_id(),
                target_mid,
                task,
                scoped,
            );
            if let Some(ask) = render_ask_coordinator(
                panel,
                target_mid,
                target_snap.header.root.coordinator_session_id(),
                Some(format!("[Sub-mission {} ({})]", task_title(task), task.key)),
                task_ask_mode(task, asked),
                mission_dispatch(&target_snap.header.root),
                scoped,
            ) {
                body = body.child(ask);
            }
            Some(workflow_drawer(
                task_title(task),
                Some((status_label.as_ref(), status_tone)),
                Some(t("missions.node.subMission")),
                actions,
                close_label,
                close,
                body,
            ))
        }
    }
}
