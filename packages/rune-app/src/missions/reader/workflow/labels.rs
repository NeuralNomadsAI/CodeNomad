//! Localized graph/camera labels and cycle-safe breadcrumb construction for workflow views.
use super::super::super::{detail::Snapshot, directory::title as summary_title};
use crate::strings::t;
use codenomad_client::missions::Summary;
use rune_theme_codenomad::missions::workflow::{
    WorkflowBreadcrumb, WorkflowCameraLabels, WorkflowGraphLabels,
};
use std::collections::HashSet;

const MAX_BREADCRUMB_DEPTH: usize = 16;

pub(in crate::missions::reader) fn workflow_graph_labels() -> WorkflowGraphLabels {
    WorkflowGraphLabels {
        canvas: t("missions.workflow.graph.canvas").to_owned(),
        canvas_role: t("missions.workflow.graph.canvasRole").to_owned(),
        nodes_count: t("missions.workflow.graph.nodesCount").to_owned(),
        edges_count: t("missions.workflow.graph.edgesCount").to_owned(),
        selected_count: t("missions.workflow.graph.selectedCount").to_owned(),
        node_role: t("missions.workflow.graph.nodeRole").to_owned(),
        group_role: t("missions.workflow.graph.groupRole").to_owned(),
        edge_role: t("missions.workflow.graph.edgeRole").to_owned(),
        selected: t("missions.workflow.graph.selected").to_owned(),
        pan_hint: t("missions.workflow.graph.panHint").to_owned(),
        box_zoom_hint: t("missions.workflow.graph.boxZoomHint").to_owned(),
        wheel_pan_hint: t("missions.workflow.graph.wheelPanHint").to_owned(),
        wheel_zoom_hint: t("missions.workflow.graph.wheelZoomHint").to_owned(),
        arrow_focus_hint: t("missions.workflow.graph.arrowFocusHint").to_owned(),
        box_zoom_exited: t("missions.workflow.graph.boxZoomExited").to_owned(),
        interaction_cancelled: t("missions.workflow.graph.interactionCancelled").to_owned(),
        selection_cleared: t("missions.workflow.graph.selectionCleared").to_owned(),
    }
}

pub(in crate::missions::reader) fn workflow_camera_labels() -> WorkflowCameraLabels {
    WorkflowCameraLabels {
        toolbar: t("missions.workflow.camera.toolbar").to_owned(),
        zoom_out: t("missions.workflow.camera.zoomOut").to_owned(),
        zoom_in: t("missions.workflow.camera.zoomIn").to_owned(),
        fit: t("missions.workflow.camera.fit").to_owned(),
        box_zoom: t("missions.workflow.camera.boxZoom").to_owned(),
    }
}

pub(in crate::missions::reader) fn workflow_export_labels()
-> rune_theme_codenomad::missions::workflow::WorkflowExportLabels {
    rune_theme_codenomad::missions::workflow::WorkflowExportLabels {
        toolbar: t("missions.workflow.export.toolbar").to_owned(),
        copy_mermaid: t("missions.workflow.export.copyMermaid").to_owned(),
        export_svg: t("missions.workflow.export.svg").to_owned(),
        download_svg: t("missions.workflow.export.downloadSvg").to_owned(),
    }
}

fn mission_label(root: &codenomad_client::missions::Header, summaries: &[Summary]) -> String {
    if let Some(title) = root.title.as_deref().filter(|s| !s.is_empty()) {
        return title.to_owned();
    }
    if let Some(row) = summaries.iter().find(|row| row.id == root.id) {
        return summary_title(row).to_owned();
    }
    if !root.excerpt.is_empty() {
        return root.excerpt.clone();
    }
    root.id.clone()
}

/// Builds `[root, ..., current]` breadcrumbs for nested sub-Missions (cycle-guarded).
pub(in crate::missions::reader) fn build_breadcrumbs(
    summaries: &[Summary],
    current: &Snapshot,
) -> Vec<WorkflowBreadcrumb> {
    let root = &current.header.root;
    let mut visited = HashSet::new();
    visited.insert(root.id.clone());
    let mut chain = vec![WorkflowBreadcrumb {
        id: root.id.clone(),
        label: mission_label(root, summaries),
        current: true,
    }];
    let mut parent = summaries
        .iter()
        .find(|row| row.id == root.id)
        .and_then(|row| row.parent_id.clone())
        .or_else(|| root.edit_configuration().and_then(|edit| edit.parent_id));
    while let Some(pid) = parent {
        if chain.len() >= MAX_BREADCRUMB_DEPTH || !visited.insert(pid.clone()) {
            break;
        }
        let row = summaries.iter().find(|row| row.id == pid);
        let label = row
            .map(|r| summary_title(r).to_owned())
            .unwrap_or_else(|| pid.clone());
        chain.push(WorkflowBreadcrumb {
            id: pid,
            label,
            current: false,
        });
        parent = row.and_then(|r| r.parent_id.clone());
    }
    chain.reverse();
    chain
}
