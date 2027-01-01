//! Read-only `rune_kit::NodeGraph` workflow adapter for Missions.
//!
//! Keeps `rune_kit` types private to the theme crate while exposing neutral scene DTOs,
//! deterministic layout metrics, an opaque graph state wrapper, interactive card renderers,
//! camera controls, breadcrumbs, and a responsive `SplitPane` inspector shell.
mod cards;
mod chrome;
mod labels;
#[cfg(test)]
mod tests;

pub use crate::document_reader::{MermaidSvgError, mermaid_svg, mermaid_web_ready_generation};
pub use chrome::{
    WorkflowBreadcrumb, WorkflowCameraLabels, WorkflowExportLabels, workflow_camera_bar,
    workflow_drawer, workflow_export_bar, workflow_header, workflow_loop_switch, workflow_shell,
};
pub use labels::WorkflowGraphLabels;

use super::StatusTone;
use crate::{kit::kit, layout::dark, tokens};
use cards::{CardActions, render_card};
use rune::{El, Icon, Tx};
use rune_kit::{
    ArrowKeys, EdgeMarkers, EdgeStroke, EdgeStyle, GraphEdge, GraphEdgeId, GraphNode, GraphNodeId,
    GridStyle, GroupLayout, GroupPadding, MarqueeAction, NodeGraph, NodeGraphChange,
    NodeGraphState, PortEndpoint, PortSide, PortSpec, PortTone, look_from_kit,
    node_graph::WheelMode,
};
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

pub(super) type IdAction<S> = Rc<dyn Fn(&mut S, String, &mut Tx)>;
type SelectAction<S> = Box<dyn Fn(&mut S, Option<String>, &mut Tx)>;

/// Returns the mounted Rune element key for a workflow node inside `graph_key`.
pub fn workflow_node_key(graph_key: &str, node_id: &str) -> String {
    rune_kit::node_el_key(graph_key, &GraphNodeId::new(node_id))
}

const IN_PORT: &str = "in";
const OUT_PORT: &str = "out";
const ZOOM_STEP: f32 = 1.2;
const MIN_SCALE: f32 = 0.2;
const MAX_SCALE: f32 = 2.5;
const OVERSCAN: f32 = 160.0;
const MUTED_EDGE_OPACITY: f32 = 0.45;
const DASH_PATTERN: [f32; 2] = [6.0, 4.0];

/// Deterministic card, gap, group-padding, and split-pane metrics exposed to the DAG layout in
/// `packages/rune-app`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkflowMetrics {
    pub root_width: f32,
    pub root_height: f32,
    pub task_width: f32,
    pub task_height: f32,
    pub loop_width: f32,
    pub loop_header_height: f32,
    pub loop_row_height: f32,
    pub loop_footer_padding: f32,
    pub sub_mission_width: f32,
    pub sub_mission_height: f32,
    pub column_gap: f32,
    pub row_gap: f32,
    /// `[top, right, bottom, left]` padding around expanded sub-Mission group children.
    pub group_padding: [f32; 4],
    pub group_min_size: [f32; 2],
    pub split_breakpoint: f32,
    pub default_split_ratio: f32,
    pub canvas_min_width: f32,
    pub drawer_min_width: f32,
    pub canvas_min_height: f32,
    pub drawer_min_height: f32,
}

pub const WORKFLOW_METRICS: WorkflowMetrics = WorkflowMetrics {
    root_width: 268.0,
    root_height: 76.0,
    task_width: 248.0,
    task_height: 82.0,
    loop_width: 288.0,
    loop_header_height: 44.0,
    loop_row_height: 30.0,
    loop_footer_padding: 8.0,
    sub_mission_width: 268.0,
    sub_mission_height: 92.0,
    column_gap: 28.0,
    row_gap: 48.0,
    group_padding: [44.0, 20.0, 20.0, 20.0],
    group_min_size: [288.0, 148.0],
    split_breakpoint: 760.0,
    default_split_ratio: 0.62,
    canvas_min_width: 280.0,
    drawer_min_width: 300.0,
    canvas_min_height: 220.0,
    drawer_min_height: 220.0,
};

impl WorkflowMetrics {
    /// Deterministic height of a collapsed loop card containing `row_count` passage rows.
    pub const fn collapsed_loop_height(&self, row_count: usize) -> f32 {
        let visible_rows = if row_count == 0 { 1 } else { row_count };
        self.loop_header_height
            + visible_rows as f32 * self.loop_row_height
            + self.loop_footer_padding
    }

    /// Whether the shell places the inspector drawer beside (`true`) or below (`false`) the
    /// canvas.
    pub fn is_wide(&self, viewport: [f32; 2]) -> bool {
        viewport[0] >= self.split_breakpoint
    }

    /// Computes the canvas viewport dimensions matching `workflow_shell`'s `SplitPane` clamping.
    pub fn canvas_viewport(&self, total: [f32; 2], drawer_open: bool, ratio: f32) -> [f32; 2] {
        const DIVIDER_WIDTH: f32 = 1.0;
        let w = total[0].max(0.0);
        let h = total[1].max(0.0);
        if !drawer_open {
            return [w, h];
        }
        let clamp_first = |span: f32, min_first: f32, min_second: f32| {
            let avail = (span - DIVIDER_WIDTH).max(0.0);
            if avail <= 0.0 {
                return 0.0;
            }
            let sum = min_first + min_second;
            let clamped = if sum >= avail {
                if sum > 0.0 {
                    (min_first / sum).clamp(0.0, 1.0)
                } else {
                    0.5
                }
            } else {
                let lo = (min_first / avail).clamp(0.0, 1.0);
                let hi = (1.0 - min_second / avail).clamp(lo, 1.0);
                ratio.clamp(0.2, 0.85).clamp(lo, hi)
            };
            avail * clamped
        };
        if self.is_wide(total) {
            [
                clamp_first(w, self.canvas_min_width, self.drawer_min_width),
                h,
            ]
        } else {
            [
                w,
                clamp_first(h, self.canvas_min_height, self.drawer_min_height),
            ]
        }
    }
}

/// Complete scene snapshot consumed by `WorkflowGraphState::sync_scene` and `WorkflowCanvas`.
#[derive(Clone, Debug, Default)]
pub struct WorkflowScene {
    pub nodes: Vec<WorkflowNode>,
    pub edges: Vec<WorkflowEdge>,
}

/// One node in a Mission workflow graph.
#[derive(Clone, Debug)]
pub struct WorkflowNode {
    pub id: String,
    /// World coordinates for top-level nodes; parent-relative coordinates when `parent` is `Some`.
    pub position: [f32; 2],
    pub size: [f32; 2],
    pub parent: Option<String>,
    pub title: String,
    pub help: Option<String>,
    pub kind: WorkflowNodeKind,
}

impl WorkflowNode {
    /// Node dimensions in world units.
    pub const fn dims(&self) -> [f32; 2] {
        self.size
    }
}

/// Visual kind and data payload of a workflow node card.
#[derive(Clone, Debug)]
pub enum WorkflowNodeKind {
    Root {
        status_label: String,
        status_tone: StatusTone,
        playbook_label: Option<String>,
        revision_label: Option<String>,
    },
    Task {
        glyph: &'static Icon,
        status_label: String,
        status_tone: StatusTone,
        verdict_label: Option<String>,
        verdict_tone: Option<StatusTone>,
        role_model: String,
        retired: bool,
        changed_badge: Option<String>,
    },
    CollapsedLoop {
        subtitle: String,
        status_tone: StatusTone,
        rows: Vec<WorkflowLoopRow>,
    },
    SubMissionCard {
        glyph: &'static Icon,
        status_label: String,
        status_tone: StatusTone,
        summary: String,
        expand_label: String,
        open_label: String,
    },
    SubMissionGroup {
        glyph: &'static Icon,
        status_label: String,
        status_tone: StatusTone,
        collapse_label: String,
        open_label: String,
    },
}

/// One clickable passage row inside a collapsed loop card, keeping technical state and verdict
/// separate.
#[derive(Clone, Debug)]
pub struct WorkflowLoopRow {
    pub step_id: String,
    pub round_label: String,
    pub title: String,
    pub glyph: &'static Icon,
    pub status_label: String,
    pub status_tone: StatusTone,
    pub verdict_label: Option<String>,
    pub verdict_tone: Option<StatusTone>,
    pub retired: bool,
    pub selected: bool,
}

/// Visual emphasis of a directed dependency edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WorkflowEdgeTone {
    #[default]
    Default,
    Active,
    Muted,
}

/// One directed dependency edge between two workflow node IDs.
#[derive(Clone, Debug)]
pub struct WorkflowEdge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub label: Option<String>,
    pub tone: WorkflowEdgeTone,
    pub dashed: bool,
}

/// Opaque camera, selection, and graph state owning the underlying `rune_kit::NodeGraphState`.
pub struct WorkflowGraphState {
    inner: NodeGraphState,
}

impl Default for WorkflowGraphState {
    fn default() -> Self {
        Self::new()
    }
}

impl WorkflowGraphState {
    pub fn new() -> Self {
        let mut inner = NodeGraphState::new();
        inner.set_wheel_mode(WheelMode::Pan);
        inner.set_default_edge_markers(EdgeMarkers::directed());
        Self { inner }
    }

    /// Synchronizes nodes and edges from `scene`, removing stale entries while preserving camera
    /// pan/zoom and current selection.
    pub fn sync_scene(&mut self, scene: &WorkflowScene) {
        let wanted_edges: HashSet<&str> = scene.edges.iter().map(|e| e.id.as_str()).collect();
        let stale_edges: Vec<GraphEdgeId> = self
            .inner
            .edges()
            .iter()
            .filter(|e| !wanted_edges.contains(e.id.as_str()))
            .map(|e| e.id.clone())
            .collect();
        if !stale_edges.is_empty() {
            self.inner.remove_edges(&stale_edges);
        }

        let wanted_nodes: HashSet<&str> = scene.nodes.iter().map(|n| n.id.as_str()).collect();
        let stale_nodes: Vec<GraphNodeId> = self
            .inner
            .nodes()
            .iter()
            .filter(|n| !wanted_nodes.contains(n.id.as_str()))
            .map(|n| n.id.clone())
            .collect();
        if !stale_nodes.is_empty() {
            self.inner.remove_nodes(&stale_nodes);
        }

        // Clear active group layouts before updating nodes so mid-sync add_node calls cannot
        // trigger refit_groups_in_place against a partial child set and corrupt coordinates.
        let existing_groups: Vec<GraphNodeId> = self
            .inner
            .nodes()
            .iter()
            .filter(|n| self.inner.is_group(&n.id))
            .map(|n| n.id.clone())
            .collect();
        for gid in &existing_groups {
            self.inner.set_group_layout(gid, None);
        }

        let [top, right, bottom, left] = WORKFLOW_METRICS.group_padding;
        let padding = GroupPadding::new(top, right, bottom, left);
        let ordered = order_parents_first(&scene.nodes);
        for spec in &ordered {
            let id = GraphNodeId::new(spec.id.clone());
            let is_group = matches!(spec.kind, WorkflowNodeKind::SubMissionGroup { .. });
            let mut node = if is_group {
                GraphNode::group(id.clone(), spec.title.clone(), spec.position)
            } else {
                GraphNode::new(id.clone(), spec.title.clone(), spec.position)
            }
            .size(spec.size[0], spec.size[1])
            .draggable(false)
            .selectable(true)
            .port(PortSpec::input(IN_PORT, IN_PORT).side(PortSide::Top))
            .port(PortSpec::output(OUT_PORT, OUT_PORT).side(PortSide::Bottom));
            if let Some(parent) = &spec.parent {
                node = node.parent(GraphNodeId::new(parent.clone()));
            }
            self.inner.add_node(node);
        }

        // Register auto-sizing group layouts bottom-up once all nodes and children are present.
        for spec in ordered.iter().rev() {
            if matches!(spec.kind, WorkflowNodeKind::SubMissionGroup { .. }) {
                self.inner.set_group_layout(
                    &GraphNodeId::new(spec.id.clone()),
                    Some(GroupLayout::new(padding, spec.size)),
                );
            }
        }

        for edge in &scene.edges {
            let edge_id = GraphEdgeId::new(edge.id.clone());
            let tone = match edge.tone {
                WorkflowEdgeTone::Active => PortTone::Accent,
                WorkflowEdgeTone::Default | WorkflowEdgeTone::Muted => PortTone::Neutral,
            };
            let mut graph_edge = GraphEdge::new(
                edge_id.clone(),
                PortEndpoint::new(edge.from.clone(), OUT_PORT),
                PortEndpoint::new(edge.to.clone(), IN_PORT),
            )
            .style(EdgeStyle::Bezier)
            .tone(tone)
            .selectable(false);
            if let Some(label) = edge.label.as_deref().filter(|s| !s.is_empty()) {
                graph_edge = graph_edge.label(label);
            }
            let stroke = match (edge.dashed, edge.tone) {
                (true, WorkflowEdgeTone::Muted) => Some(
                    EdgeStroke::new()
                        .with_dash(DASH_PATTERN)
                        .with_opacity(MUTED_EDGE_OPACITY),
                ),
                (true, _) => Some(EdgeStroke::new().with_dash(DASH_PATTERN)),
                (false, WorkflowEdgeTone::Muted) => {
                    Some(EdgeStroke::new().with_opacity(MUTED_EDGE_OPACITY))
                }
                (false, _) => None,
            };
            match stroke {
                Some(stroke) => self.inner.add_edge_with_stroke(graph_edge, stroke),
                None => {
                    self.inner.clear_edge_stroke(&edge_id);
                    self.inner.add_edge(graph_edge);
                }
            }
        }
        self.inner.sync_live_shapes();
    }

    pub fn scale(&self) -> f32 {
        self.inner.scale()
    }

    pub fn zoom_percent(&self) -> u32 {
        (self.inner.scale() * 100.0).round().clamp(1.0, 999.0) as u32
    }

    pub fn zoom_in(&mut self, tx: &mut Tx) {
        self.inner.camera_mut().zoom_by(ZOOM_STEP, tx);
        self.inner.sync_live_shapes();
    }

    pub fn zoom_out(&mut self, tx: &mut Tx) {
        self.inner.camera_mut().zoom_by(1.0 / ZOOM_STEP, tx);
        self.inner.sync_live_shapes();
    }

    pub fn fit_graph(&mut self, tx: &mut Tx) {
        self.inner.fit_graph(tx);
    }

    pub fn zoom_to_rect(&mut self, rect: [f32; 4], tx: &mut Tx) {
        self.inner.zoom_to_rect(rect, tx);
    }

    pub fn box_zoom_mode(&self) -> bool {
        self.inner.box_zoom_mode()
    }

    pub fn set_box_zoom_mode(&mut self, enabled: bool) {
        self.inner.set_box_zoom_mode(enabled);
    }

    pub fn toggle_box_zoom_mode(&mut self) -> bool {
        let next = !self.inner.box_zoom_mode();
        self.inner.set_box_zoom_mode(next);
        next
    }

    pub fn select_node(&mut self, id: Option<&str>) {
        match id {
            Some(id) => {
                self.inner.select_node(&GraphNodeId::new(id), false);
            }
            None => {
                self.inner.clear_selection();
            }
        }
    }

    pub fn selected_node(&self) -> Option<&str> {
        self.inner
            .selected_nodes()
            .iter()
            .next()
            .map(GraphNodeId::as_str)
    }

    #[cfg(test)]
    pub(super) fn node_count(&self) -> usize {
        self.inner.nodes().len()
    }

    #[cfg(test)]
    pub(super) fn edge_count(&self) -> usize {
        self.inner.edges().len()
    }

    #[cfg(test)]
    pub(super) fn is_group(&self, id: &str) -> bool {
        self.inner.is_group(&GraphNodeId::new(id))
    }

    #[cfg(test)]
    pub(super) fn node_rect(&self, id: &str) -> Option<[f32; 4]> {
        let node = self.inner.node(&GraphNodeId::new(id))?;
        Some([
            node.position[0],
            node.position[1],
            node.size[0],
            node.size[1],
        ])
    }
}

fn order_parents_first(nodes: &[WorkflowNode]) -> Vec<&WorkflowNode> {
    let by_id: HashMap<&str, &WorkflowNode> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut visited = HashSet::with_capacity(nodes.len());
    let mut out = Vec::with_capacity(nodes.len());

    fn push<'a>(
        node: &'a WorkflowNode,
        by_id: &HashMap<&str, &'a WorkflowNode>,
        visited: &mut HashSet<&'a str>,
        out: &mut Vec<&'a WorkflowNode>,
        depth: usize,
    ) {
        if depth > by_id.len() || !visited.insert(node.id.as_str()) {
            return;
        }
        if let Some(parent_id) = node.parent.as_deref()
            && let Some(parent) = by_id.get(parent_id)
        {
            push(parent, by_id, visited, out, depth + 1);
        }
        out.push(node);
    }

    for node in nodes {
        push(node, &by_id, &mut visited, &mut out, 0);
    }
    out
}

/// Builder wrapping `rune_kit::NodeGraph` in read-only mode with hidden passive ports, box-zoom
/// marquee, RTL-safe physical layers, and interactive Mission workflow cards.
pub struct WorkflowCanvas<S> {
    lens: Rc<dyn Fn(&mut S) -> &mut WorkflowGraphState>,
    key: String,
    label: Option<String>,
    labels: Option<WorkflowGraphLabels>,
    on_node_select: Option<SelectAction<S>>,
    on_node_activate: Option<IdAction<S>>,
    actions: CardActions<S>,
}

impl<S: 'static> WorkflowCanvas<S> {
    pub fn new(lens: impl for<'a> Fn(&'a mut S) -> &'a mut WorkflowGraphState + 'static) -> Self {
        Self {
            lens: Rc::new(lens),
            key: "mission-workflow-graph".into(),
            label: None,
            labels: None,
            on_node_select: None,
            on_node_activate: None,
            actions: CardActions {
                on_step_activate: None,
                on_sub_mission_expand: None,
                on_sub_mission_collapse: None,
                on_sub_mission_open: None,
            },
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = key.into();
        self
    }

    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }

    pub fn labels(mut self, labels: WorkflowGraphLabels) -> Self {
        self.labels = Some(labels);
        self
    }

    /// Fires on single-click selection, arrow-key focus changes, empty-canvas clicks, and
    /// `Escape` clears. Callers closing the inspector drawer should call
    /// `WorkflowGraphState::select_node(None)` if they want clicking the same node again to
    /// re-emit selection.
    pub fn on_node_select(mut self, f: impl Fn(&mut S, Option<String>, &mut Tx) + 'static) -> Self {
        self.on_node_select = Some(Box::new(f));
        self
    }

    pub fn on_node_activate(mut self, f: impl Fn(&mut S, String, &mut Tx) + 'static) -> Self {
        self.on_node_activate = Some(Rc::new(f));
        self
    }

    pub fn on_step_activate(mut self, f: impl Fn(&mut S, String, &mut Tx) + 'static) -> Self {
        self.actions.on_step_activate = Some(Rc::new(f));
        self
    }

    pub fn on_sub_mission_expand(mut self, f: impl Fn(&mut S, String, &mut Tx) + 'static) -> Self {
        self.actions.on_sub_mission_expand = Some(Rc::new(f));
        self
    }

    pub fn on_sub_mission_collapse(
        mut self,
        f: impl Fn(&mut S, String, &mut Tx) + 'static,
    ) -> Self {
        self.actions.on_sub_mission_collapse = Some(Rc::new(f));
        self
    }

    pub fn on_sub_mission_open(mut self, f: impl Fn(&mut S, String, &mut Tx) + 'static) -> Self {
        self.actions.on_sub_mission_open = Some(Rc::new(f));
        self
    }

    pub fn build(
        self,
        state: &WorkflowGraphState,
        scene: &WorkflowScene,
        viewport: [f32; 2],
    ) -> El {
        let is_dark = dark();
        let t = tokens(is_dark);
        let k = kit(is_dark);
        let mut look = look_from_kit(&k);
        look.grid = t.color("border-muted").alpha(0.65);

        let by_id: Rc<HashMap<String, WorkflowNode>> = Rc::new(
            scene
                .nodes
                .iter()
                .map(|node| (node.id.clone(), node.clone()))
                .collect(),
        );
        let actions = self.actions;
        let lens = self.lens;
        let mut graph = NodeGraph::new(move |s: &mut S| &mut lens(s).inner)
            .key(self.key)
            .look(look)
            .grid(GridStyle::Dots { spacing: 24.0 })
            .read_only(true)
            .show_ports(false)
            .focusable_edges(false)
            .arrow_keys(ArrowKeys::Focus)
            .wheel_mode(WheelMode::Pan)
            .marquee_action(MarqueeAction::Zoom)
            .min_scale(MIN_SCALE)
            .max_scale(MAX_SCALE)
            .overscan(OVERSCAN)
            .labels_rc(Some(self.labels.unwrap_or_default().into_labels_fn()))
            .node_view(move |gnode, ctx, _| match by_id.get(gnode.id.as_str()) {
                Some(spec) => render_card(spec, gnode.size, ctx.selected, &actions),
                None => rune::el(),
            });
        if let Some(label) = self.label {
            graph = graph.label(label);
        }
        if let Some(on_node_select) = self.on_node_select {
            graph = graph.on_change(move |s, change, tx| {
                if let NodeGraphChange::SelectionChanged { nodes, .. } = change {
                    on_node_select(s, nodes.first().map(|id| id.as_str().to_owned()), tx);
                }
            });
        }
        if let Some(on_node_activate) = self.on_node_activate {
            graph = graph.on_node_activate(move |s, id, tx| {
                on_node_activate(s, id.as_str().to_owned(), tx);
            });
        }
        graph.build(&state.inner, viewport, &k)
    }
}
