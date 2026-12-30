//! Localizable accessible labels, role descriptions, and announcements for the read-only
//! workflow `NodeGraph`.
use rune_kit::{
    ArrowKeys, MarqueeAction, NodeGraphLabel, NodeGraphLabelsFn, node_graph::WheelMode,
};
use std::rc::Rc;

/// Localized accessible strings for `WorkflowCanvas` (read-only mode, ports hidden).
#[derive(Clone, Debug)]
pub struct WorkflowGraphLabels {
    pub canvas: String,
    pub canvas_role: String,
    pub nodes_count: String,
    pub edges_count: String,
    pub selected_count: String,
    pub node_role: String,
    pub group_role: String,
    pub edge_role: String,
    pub selected: String,
    pub pan_hint: String,
    pub box_zoom_hint: String,
    pub wheel_pan_hint: String,
    pub wheel_zoom_hint: String,
    pub arrow_focus_hint: String,
    pub box_zoom_exited: String,
    pub interaction_cancelled: String,
    pub selection_cleared: String,
}

impl Default for WorkflowGraphLabels {
    fn default() -> Self {
        Self {
            canvas: "Mission workflow".into(),
            canvas_role: "workflow graph".into(),
            nodes_count: "{count} nodes".into(),
            edges_count: "{count} edges".into(),
            selected_count: "Selected {count} items".into(),
            node_role: "workflow node".into(),
            group_role: "sub-mission group".into(),
            edge_role: "dependency".into(),
            selected: "Selected".into(),
            pan_hint: "Drag to pan".into(),
            box_zoom_hint: "Shift+drag to box zoom".into(),
            wheel_pan_hint: "Ctrl/Cmd+scroll to zoom".into(),
            wheel_zoom_hint: "Scroll to zoom".into(),
            arrow_focus_hint: "Use arrow keys to switch nodes.".into(),
            box_zoom_exited: "Exited box zoom mode".into(),
            interaction_cancelled: "Cancelled graph interaction".into(),
            selection_cleared: "Cleared selection".into(),
        }
    }
}

fn format_count(template: &str, count: usize) -> String {
    template.replace("{count}", &count.to_string())
}

impl WorkflowGraphLabels {
    /// Converts these labels into a `rune_kit::NodeGraphLabelsFn` matching the read-only viewer
    /// (omitting port counts and editing/deletion hints).
    pub(super) fn into_labels_fn(self) -> NodeGraphLabelsFn {
        Rc::new(move |label: NodeGraphLabel<'_>| match label {
            NodeGraphLabel::Canvas => Some(self.canvas.clone()),
            NodeGraphLabel::CanvasRole => Some(self.canvas_role.clone()),
            NodeGraphLabel::CanvasDescription {
                nodes,
                edges,
                marquee_action,
                wheel_mode,
                ..
            } => {
                let nodes_text = format_count(&self.nodes_count, nodes);
                let edges_text = format_count(&self.edges_count, edges);
                let marquee_hint = match marquee_action {
                    MarqueeAction::Select => "",
                    MarqueeAction::Zoom => self.box_zoom_hint.as_str(),
                };
                let wheel_hint = match wheel_mode {
                    WheelMode::Pan => self.wheel_pan_hint.as_str(),
                    WheelMode::Zoom => self.wheel_zoom_hint.as_str(),
                };
                if marquee_hint.is_empty() {
                    Some(format!(
                        "{nodes_text}, {edges_text}. {}, {wheel_hint}.",
                        self.pan_hint
                    ))
                } else {
                    Some(format!(
                        "{nodes_text}, {edges_text}. {}, {marquee_hint}, {wheel_hint}.",
                        self.pan_hint
                    ))
                }
            }
            NodeGraphLabel::NodeRole => Some(self.node_role.clone()),
            NodeGraphLabel::GroupRole => Some(self.group_role.clone()),
            NodeGraphLabel::NodeDescription {
                selected,
                arrow_keys,
                ..
            } => {
                let mut parts = Vec::new();
                if selected {
                    parts.push(self.selected.as_str());
                }
                if arrow_keys == ArrowKeys::Focus {
                    parts.push(self.arrow_focus_hint.as_str());
                }
                if parts.is_empty() {
                    None
                } else {
                    Some(parts.join(". "))
                }
            }
            NodeGraphLabel::Edge { from, to } => Some(format!("{from} -> {to}")),
            NodeGraphLabel::EdgeRole | NodeGraphLabel::EdgeLabelRole => {
                Some(self.edge_role.clone())
            }
            NodeGraphLabel::EdgeDescription { .. } => None,
            NodeGraphLabel::AnnounceNodeFocused { title } => Some(title.to_owned()),
            NodeGraphLabel::AnnounceBoxZoomExited => Some(self.box_zoom_exited.clone()),
            NodeGraphLabel::AnnounceInteractionCancelled => {
                Some(self.interaction_cancelled.clone())
            }
            NodeGraphLabel::AnnounceSelectionCleared => Some(self.selection_cleared.clone()),
            NodeGraphLabel::AnnounceSelectedCount { count } => {
                Some(format_count(&self.selected_count, count))
            }
            _ => None,
        })
    }
}
