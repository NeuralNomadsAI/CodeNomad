//! Interactive `NodeGraph` view of a Mission with loop grouping, sub-Missions, camera bar, and
//! responsive `SplitPane` inspector drawer.
use super::{
    super::{detail::Snapshot, directory::Panel, questions::OpenQuestion, task_rows::OpenTask},
    ReaderTarget,
    view::Scoped,
    workflow::{
        WorkflowViewMode,
        drawer::render_drawer,
        labels::{
            build_breadcrumbs, workflow_camera_labels, workflow_export_labels,
            workflow_graph_labels,
        },
    },
};
use crate::strings::{locale, t};
use rune::{El, col};
use rune_theme_codenomad::{
    feedback,
    layout::Layout,
    missions::{
        self as mtheme, ActionTone,
        workflow::{
            WORKFLOW_METRICS, WorkflowCanvas, WorkflowGraphState, workflow_camera_bar,
            workflow_export_bar, workflow_header, workflow_loop_switch, workflow_shell,
        },
    },
};
use std::rc::Rc;

/// The Summary / Node view choice, or on a task page a compact way back to the nodes.
pub(super) fn mode_switch<S: 'static>(
    panel: &Panel,
    target: &ReaderTarget,
    scoped: &Scoped<S>,
) -> Option<El> {
    let owner = scoped.clone();
    match target {
        ReaderTarget::Overview { .. } => Some(mtheme::reader_mode_switch(
            t("missions.control.overview"),
            [t("missionsPanel.overview"), t("missionsPanel.nodeView")],
            usize::from(panel.reader.is_graph_open()),
            locale(),
            move |s: &mut S, index, tx| {
                if let Some(panel) = owner.get(s) {
                    panel.reader.show_graph(index == 1);
                    if index == 1 {
                        panel.sync_workflow_now();
                    }
                    panel.wake();
                    tx.instant();
                }
            },
        )),
        ReaderTarget::Task { mission_id, .. } => {
            let mission_id = mission_id.clone();
            Some(
                mtheme::toolbar_icon_button(
                    &mtheme::WORKFLOW,
                    t("missionsPanel.nodeView"),
                    ActionTone::Neutral,
                    false,
                    false,
                    None,
                    move |s: &mut S, tx| {
                        if let Some(panel) = owner.get(s) {
                            panel.reader.show_graph(true);
                            panel.select_mission(&mission_id);
                            panel.sync_workflow_now();
                            panel.wake();
                            tx.instant();
                            tx.focus("mission-reader-mode-1", tx.focus_visible());
                        }
                    },
                )
                .key("mission-reader-nodes"),
            )
        }
        ReaderTarget::Playbook { .. } => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn graph_body<S: 'static>(
    panel: &Panel,
    snapshot: &Snapshot,
    mission_id: &str,
    graph_lens: impl for<'a> Fn(&'a mut S, &Rc<()>) -> &'a mut WorkflowGraphState + 'static,
    viewport: [f32; 2],
    open_conversation: Option<OpenTask<S>>,
    open_question: Option<OpenQuestion<S>>,
    scoped: &Scoped<S>,
) -> El {
    if snapshot.tasks.shown().is_empty() && panel.detail.failed && !panel.detail.busy() {
        return rune::el();
    }
    if snapshot.tasks.shown().is_empty() {
        let note = feedback::status_note(t("missionsPanel.nodeView.empty"));
        return mtheme::reader_column(col().child(note));
    }

    let breadcrumbs = build_breadcrumbs(&panel.summaries, snapshot);
    let plan_note = snapshot
        .header
        .root
        .plan_note()
        .map(|n| n.reason.as_str())
        .filter(|s| !s.trim().is_empty());

    let mode_owner = scoped.clone();
    let loop_switch = workflow_loop_switch(
        t("missions.workflow.loops.label"),
        [
            t("missions.workflow.loops.collapsed"),
            t("missions.workflow.loops.expanded"),
        ],
        usize::from(panel.reader.workflow.mode == WorkflowViewMode::Expanded),
        locale(),
        move |s: &mut S, index, tx| {
            if let Some(p) = mode_owner.get(s) {
                p.reader.workflow.set_mode(if index == 1 {
                    WorkflowViewMode::Expanded
                } else {
                    WorkflowViewMode::Collapsed
                });
                p.sync_workflow_now();
                p.wake();
                tx.instant();
            }
        },
    );

    let zoom_out_owner = scoped.clone();
    let zoom_in_owner = scoped.clone();
    let fit_owner = scoped.clone();
    let box_owner = scoped.clone();
    let camera_bar = workflow_camera_bar(
        &workflow_camera_labels(),
        panel.reader.workflow.graph.zoom_percent(),
        panel.reader.workflow.graph.box_zoom_mode(),
        move |s: &mut S, tx| {
            if let Some(p) = zoom_out_owner.get(s) {
                p.reader.workflow.graph_mut().zoom_out(tx);
                p.wake();
            }
        },
        move |s: &mut S, tx| {
            if let Some(p) = zoom_in_owner.get(s) {
                p.reader.workflow.graph_mut().zoom_in(tx);
                p.wake();
            }
        },
        move |s: &mut S, tx| {
            if let Some(p) = fit_owner.get(s) {
                p.reader.workflow.pending_fit = false;
                p.reader.workflow.graph_mut().fit_graph(tx);
                p.wake();
            }
        },
        move |s: &mut S, tx| {
            if let Some(p) = box_owner.get(s) {
                p.reader.workflow.graph_mut().toggle_box_zoom_mode();
                p.wake();
                tx.instant();
            }
        },
    );

    let export_labels = workflow_export_labels();
    let copy_owner = scoped.clone();
    let svg_owner = scoped.clone();
    let ready_owner = scoped.clone();
    let export_bar = workflow_export_bar(
        &export_labels,
        panel.reader.workflow.export.is_svg_busy(),
        panel.reader.workflow.export.is_svg_ready(),
        move |s: &mut S, tx| {
            if let Some(p) = copy_owner.get(s) {
                p.reader
                    .workflow
                    .export
                    .copy_mermaid(&p.reader.workflow.cached_scene, tx);
                p.wake();
                tx.instant();
            }
        },
        move |s: &mut S, tx| {
            if let Some(p) = svg_owner.get(s) {
                let Some(snap) = p.detail.snapshot.as_ref() else {
                    return;
                };
                let title = snap
                    .header
                    .root
                    .title
                    .as_deref()
                    .filter(|v| !v.is_empty())
                    .unwrap_or(&snap.header.root.excerpt)
                    .to_owned();
                let mission_id = snap.header.root.id.clone();
                let scene = p.reader.workflow.cached_scene.clone();
                p.reader.workflow.export.begin_svg_export(
                    &scene,
                    &title,
                    &mission_id,
                    &svg_owner,
                    tx,
                );
                p.wake();
                tx.instant();
            }
        },
        move |s: &mut S, tx| {
            if let Some(p) = ready_owner.get(s) {
                p.reader.workflow.export.download_ready_svg();
                p.wake();
                tx.instant();
            }
        },
    );

    let crumb_owner = scoped.clone();
    let header = workflow_header(
        &breadcrumbs,
        plan_note,
        [loop_switch],
        [camera_bar, export_bar],
        move |s: &mut S, id, tx| {
            if let Some(p) = crumb_owner.get(s) {
                p.select_mission(&id);
                p.reader.show_graph(true);
                p.sync_workflow_now();
                p.wake();
                tx.instant();
            }
        },
    );

    let drawer = render_drawer(
        panel,
        snapshot,
        mission_id,
        open_conversation.as_ref(),
        open_question.as_ref(),
        scoped,
    );
    let canvas_viewport = WORKFLOW_METRICS.canvas_viewport(
        viewport,
        drawer.is_some(),
        panel.reader.workflow.split_ratio,
    );
    let lens_scope = panel.scope.clone();
    let select_owner = scoped.clone();
    let activate_owner = scoped.clone();
    let step_owner = scoped.clone();
    let expand_owner = scoped.clone();
    let collapse_owner = scoped.clone();
    let open_owner = scoped.clone();
    let canvas = WorkflowCanvas::new(move |s: &mut S| graph_lens(s, &lens_scope))
        .key("mission-workflow-graph")
        .label(t("missionsPanel.tasks"))
        .labels(workflow_graph_labels())
        .on_node_select(move |s: &mut S, node_id, tx| {
            if let Some(p) = select_owner.get(s)
                && let Some(snap) = p.detail.snapshot.take()
            {
                let changed = p.reader.workflow.select_node_id(node_id, &snap);
                p.detail.snapshot = Some(snap);
                if changed {
                    p.reader.clear_disclosures();
                    p.acknowledge_workflow_selection();
                }
                p.wake();
                tx.instant();
            }
        })
        .on_node_activate(move |s: &mut S, node_id, tx| {
            if let Some(p) = activate_owner.get(s)
                && let Some(snap) = p.detail.snapshot.as_ref()
            {
                let (mid, rest) = p.reader.workflow.resolve_scope(&node_id, snap);
                if let Some(key) = rest.strip_prefix("step:")
                    && let Some(target_snap) = if mid == snap.header.root.id {
                        Some(snap)
                    } else {
                        p.reader.workflow.sub_snapshot(mid)
                    }
                    && let Some(task) = target_snap.tasks.find_by_key(key)
                {
                    if let Some(child_id) = task.child_mission_id().map(str::to_owned) {
                        p.select_mission(&child_id);
                        p.reader.show_graph(true);
                        p.sync_workflow_now();
                    } else {
                        let is_sub = mid != snap.header.root.id;
                        let (mid, tid, tkey) = (mid.to_owned(), task.id.clone(), task.key.clone());
                        if is_sub {
                            p.select_mission(&mid);
                        }
                        p.select_task(&mid, &tid, &tkey);
                        tx.focus("mission-reader-close", tx.focus_visible());
                    }
                    p.wake();
                    tx.instant();
                }
            }
        })
        .on_step_activate(move |s: &mut S, step_id, tx| {
            if let Some(p) = step_owner.get(s)
                && let Some(snap) = p.detail.snapshot.take()
            {
                let changed = p.reader.workflow.activate_step_id(&step_id, &snap);
                p.detail.snapshot = Some(snap);
                if changed {
                    p.reader.clear_disclosures();
                    p.acknowledge_workflow_selection();
                }
                p.wake();
                tx.instant();
            }
        })
        .on_sub_mission_expand(move |s: &mut S, node_id, tx| {
            if let Some(p) = expand_owner.get(s)
                && let Some(snap) = p.detail.snapshot.take()
            {
                p.reader.workflow.expand_sub_mission(&node_id, &snap);
                p.detail.snapshot = Some(snap);
                p.sync_workflow_now();
                p.wake();
                tx.instant();
            }
        })
        .on_sub_mission_collapse(move |s: &mut S, node_id, tx| {
            if let Some(p) = collapse_owner.get(s)
                && let Some(snap) = p.detail.snapshot.take()
            {
                let closed = p.reader.workflow.collapse_sub_mission(&node_id, &snap);
                p.detail.snapshot = Some(snap);
                if closed {
                    p.reader.clear_disclosures();
                }
                p.sync_workflow_now();
                p.wake();
                tx.instant();
            }
        })
        .on_sub_mission_open(move |s: &mut S, node_id, tx| {
            if let Some(p) = open_owner.get(s) {
                let child = p
                    .detail
                    .snapshot
                    .as_ref()
                    .and_then(|snap| p.reader.workflow.child_mission_for_node(&node_id, snap));
                if let Some(child_id) = child {
                    p.select_mission(&child_id);
                    p.reader.show_graph(true);
                    p.sync_workflow_now();
                    p.wake();
                    tx.instant();
                }
            }
        })
        .build(
            &panel.reader.workflow.graph,
            &panel.reader.workflow.cached_scene,
            canvas_viewport,
        );

    let split_owner = scoped.clone();
    let fit_layout_owner = scoped.clone();
    let shell = workflow_shell(
        canvas,
        drawer,
        viewport,
        panel.reader.workflow.split_ratio,
        t("missions.workflow.split.divider"),
        move |s: &mut S, ratio, tx| {
            if let Some(p) = split_owner.get(s) {
                p.reader.workflow.set_split_ratio(ratio);
                p.wake();
                tx.instant();
            }
        },
    )
    .on_layout_tx(move |s: &mut S, [_, _, w, h], tx| {
        if w > 0.0
            && h > 0.0
            && let Some(p) = fit_layout_owner.get(s)
            && p.reader.workflow.pending_fit
        {
            p.reader.workflow.pending_fit = false;
            p.reader.workflow.graph_mut().fit_graph(tx);
        }
    });

    let notice = panel.reader.workflow.export.render_export_notice();
    col()
        .full_width()
        .remaining()
        .child(header)
        .children(notice)
        .child(shell)
}
