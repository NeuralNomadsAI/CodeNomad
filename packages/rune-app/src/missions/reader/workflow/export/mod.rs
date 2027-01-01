//! Export a Mission workflow scene as Mermaid flowchart text or a standalone SVG file.
#[cfg(not(target_arch = "wasm32"))]
use crate::platform;
use crate::{missions::reader::view::Scoped, strings::t};
#[cfg(not(target_arch = "wasm32"))]
use codenomad_client::{Receiver, TryRecvError};
use rune::{El, Tx};
use rune_theme_codenomad::{
    feedback,
    missions::{
        self as mtheme, CalloutTone,
        workflow::{
            MermaidSvgError, WorkflowNode, WorkflowNodeKind, WorkflowScene, mermaid_svg,
            mermaid_web_ready_generation,
        },
    },
};
use std::collections::{HashMap, HashSet};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Arc;

const MAX_LOOP_ROWS: usize = 8;
const MAX_SLUG_LEN: usize = 48;
const MAX_WEB_SVG_RETRIES: u8 = 16;

/// Serializes the rendered workflow scene as a `flowchart TD` Mermaid diagram.
pub(in crate::missions::reader) fn scene_to_mermaid(scene: &WorkflowScene) -> String {
    let mut id_map: HashMap<&str, String> = HashMap::with_capacity(scene.nodes.len());
    let mut children_by_parent: HashMap<&str, Vec<&WorkflowNode>> = HashMap::new();
    for (idx, node) in scene.nodes.iter().enumerate() {
        id_map.insert(node.id.as_str(), format!("n{idx}"));
    }
    let mut roots = Vec::new();
    for node in &scene.nodes {
        if let Some(parent) = node.parent.as_deref()
            && id_map.contains_key(parent)
        {
            children_by_parent.entry(parent).or_default().push(node);
        } else {
            roots.push(node);
        }
    }
    let non_empty_groups: HashSet<&str> = scene
        .nodes
        .iter()
        .filter(|node| matches!(node.kind, WorkflowNodeKind::SubMissionGroup { .. }))
        .filter(|node| {
            children_by_parent
                .get(node.id.as_str())
                .is_some_and(|c| !c.is_empty())
        })
        .map(|node| node.id.as_str())
        .collect();

    let mut out = String::from("flowchart TD\n");
    let mut visited = HashSet::with_capacity(scene.nodes.len());
    for node in roots {
        emit_node(
            node,
            1,
            &id_map,
            &children_by_parent,
            &non_empty_groups,
            &mut visited,
            &mut out,
        );
    }
    for node in &scene.nodes {
        emit_node(
            node,
            1,
            &id_map,
            &children_by_parent,
            &non_empty_groups,
            &mut visited,
            &mut out,
        );
    }

    for edge in &scene.edges {
        let (Some(from), Some(to)) = (id_map.get(edge.from.as_str()), id_map.get(edge.to.as_str()))
        else {
            continue;
        };
        let arrow = if edge.dashed { "-.->" } else { "-->" };
        let label = edge
            .label
            .as_deref()
            .map(clean_line)
            .filter(|s| !s.is_empty());
        match label {
            Some(text) => {
                out.push_str(&format!(
                    "    {from} {arrow}|\"{}\"| {to}\n",
                    escape_html(&text)
                ));
            }
            None => {
                out.push_str(&format!("    {from} {arrow} {to}\n"));
            }
        }
    }
    out
}

fn emit_node<'a>(
    node: &'a WorkflowNode,
    depth: usize,
    id_map: &HashMap<&str, String>,
    children_by_parent: &HashMap<&str, Vec<&'a WorkflowNode>>,
    non_empty_groups: &HashSet<&str>,
    visited: &mut HashSet<&'a str>,
    out: &mut String,
) {
    if !visited.insert(node.id.as_str()) {
        return;
    }
    let Some(id) = id_map.get(node.id.as_str()) else {
        return;
    };
    let indent = "    ".repeat(depth);
    let label = format_node_label(node);
    if non_empty_groups.contains(node.id.as_str()) {
        out.push_str(&format!("{indent}subgraph {id}[\"{label}\"]\n"));
        if let Some(children) = children_by_parent.get(node.id.as_str()) {
            for child in children {
                emit_node(
                    child,
                    depth + 1,
                    id_map,
                    children_by_parent,
                    non_empty_groups,
                    visited,
                    out,
                );
            }
        }
        out.push_str(&format!("{indent}end\n"));
        return;
    }
    let (open, close) = match node.kind {
        WorkflowNodeKind::Root { .. } => ("([\"", "\"])"),
        WorkflowNodeKind::Task { .. } | WorkflowNodeKind::CollapsedLoop { .. } => ("[\"", "\"]"),
        WorkflowNodeKind::SubMissionCard { .. } | WorkflowNodeKind::SubMissionGroup { .. } => {
            ("[[\"", "\"]]")
        }
    };
    out.push_str(&format!("{indent}{id}{open}{label}{close}\n"));
}

fn format_node_label(node: &WorkflowNode) -> String {
    let mut lines = vec![clean_line(&node.title)];
    match &node.kind {
        WorkflowNodeKind::Root {
            status_label,
            playbook_label,
            revision_label,
            ..
        } => {
            let mut meta = vec![clean_line(status_label)];
            if let Some(playbook) = playbook_label
                .as_deref()
                .map(clean_line)
                .filter(|s| !s.is_empty())
            {
                meta.push(playbook);
            }
            if let Some(rev) = revision_label
                .as_deref()
                .map(clean_line)
                .filter(|s| !s.is_empty())
            {
                meta.push(rev);
            }
            lines.push(meta.join(" · "));
        }
        WorkflowNodeKind::Task {
            status_label,
            verdict_label,
            role_model,
            ..
        } => {
            let mut meta = vec![clean_line(status_label)];
            if let Some(verdict) = verdict_label
                .as_deref()
                .map(clean_line)
                .filter(|s| !s.is_empty())
            {
                meta.push(verdict);
            }
            lines.push(meta.join(" · "));
            let role = clean_line(role_model);
            if !role.is_empty() {
                lines.push(role);
            }
        }
        WorkflowNodeKind::CollapsedLoop { subtitle, rows, .. } => {
            let sub = clean_line(subtitle);
            if !sub.is_empty() {
                lines.push(sub);
            }
            for row in rows.iter().take(MAX_LOOP_ROWS) {
                let mut state = clean_line(&row.status_label);
                if let Some(verdict) = row
                    .verdict_label
                    .as_deref()
                    .map(clean_line)
                    .filter(|s| !s.is_empty())
                {
                    state = format!("{state} / {verdict}");
                }
                lines.push(format!(
                    "{} {} ({state})",
                    clean_line(&row.round_label),
                    clean_line(&row.title)
                ));
            }
            if rows.len() > MAX_LOOP_ROWS {
                lines.push(format!("+{}", rows.len() - MAX_LOOP_ROWS));
            }
        }
        WorkflowNodeKind::SubMissionCard {
            status_label,
            summary,
            ..
        } => {
            let mut meta = vec![clean_line(status_label)];
            let sum = clean_line(summary);
            if !sum.is_empty() {
                meta.push(sum);
            }
            lines.push(meta.join(" · "));
        }
        WorkflowNodeKind::SubMissionGroup { status_label, .. } => {
            let status = clean_line(status_label);
            if !status.is_empty() {
                lines.push(status);
            }
        }
    }
    escape_lines(&lines)
}

fn clean_line(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut pending_space = false;
    for ch in raw.chars() {
        if ch.is_control() || ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(ch);
    }
    out
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_lines(lines: &[String]) -> String {
    lines
        .iter()
        .map(|line| escape_html(line))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("<br/>")
}

fn slugify(raw: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            out.push(ch.to_ascii_lowercase());
            dash = false;
            if out.len() >= MAX_SLUG_LEN {
                break;
            }
        } else if !out.is_empty() {
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

pub(in crate::missions::reader) fn export_filename(title: &str, mission_id: &str) -> String {
    let slug = slugify(title);
    let stem = if !slug.is_empty() {
        slug
    } else {
        let id = slugify(mission_id);
        if !id.is_empty() {
            id
        } else {
            "mission".to_owned()
        }
    };
    format!("{stem}-workflow.svg")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::missions::reader) enum ExportNotice {
    CopiedMermaid,
    LoadingSvg,
    SvgReady,
    SavedSvg,
    TooLarge,
    Failed,
}

struct PendingWebSvg {
    source: String,
    filename: String,
    started_gen: u64,
    retries: u8,
}

#[derive(Default)]
pub(in crate::missions::reader) struct WorkflowExportState {
    notice: Option<ExportNotice>,
    pending_web_svg: Option<PendingWebSvg>,
    ready_web_svg: Option<(String, Vec<u8>)>,
    #[cfg(not(target_arch = "wasm32"))]
    picking: Option<u64>,
    #[cfg(not(target_arch = "wasm32"))]
    write_flight: Option<(u64, Receiver<bool>)>,
    generation: u64,
}

impl WorkflowExportState {
    pub(in crate::missions::reader) fn is_svg_busy(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.pending_web_svg.is_some() || self.picking.is_some() || self.write_flight.is_some()
        }
        #[cfg(target_arch = "wasm32")]
        {
            self.pending_web_svg.is_some()
        }
    }

    pub(in crate::missions::reader) fn is_svg_ready(&self) -> bool {
        self.ready_web_svg.is_some()
    }

    pub(in crate::missions::reader) fn on_scene_change(&mut self) {
        let cleared_web =
            self.pending_web_svg.take().is_some() || self.ready_web_svg.take().is_some();
        if cleared_web {
            self.generation = self.generation.wrapping_add(1);
        }
        #[cfg(not(target_arch = "wasm32"))]
        let native_busy = self.picking.is_some() || self.write_flight.is_some();
        #[cfg(target_arch = "wasm32")]
        let native_busy = false;
        if !native_busy {
            self.notice = None;
        }
    }

    pub(in crate::missions::reader) fn reset(&mut self) {
        self.notice = None;
        self.pending_web_svg = None;
        self.ready_web_svg = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.picking = None;
            self.write_flight = None;
        }
        self.generation = self.generation.wrapping_add(1);
    }

    pub(in crate::missions::reader) fn copy_mermaid(&mut self, scene: &WorkflowScene, tx: &mut Tx) {
        let source = scene_to_mermaid(scene);
        self.pending_web_svg = None;
        self.ready_web_svg = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.picking = None;
            self.write_flight = None;
        }
        self.generation = self.generation.wrapping_add(1);
        tx.copy(source);
        self.notice = Some(ExportNotice::CopiedMermaid);
    }

    pub(in crate::missions::reader) fn begin_svg_export<S: 'static>(
        &mut self,
        scene: &WorkflowScene,
        title: &str,
        mission_id: &str,
        scoped: &Scoped<S>,
        tx: &mut Tx,
    ) {
        if self.is_svg_busy() {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let epoch = self.generation;
        self.pending_web_svg = None;
        self.ready_web_svg = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.picking = None;
            self.write_flight = None;
        }
        let source = scene_to_mermaid(scene);
        let filename = export_filename(title, mission_id);
        match mermaid_svg(&source) {
            Ok(svg) => {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    self.picking = Some(epoch);
                    self.notice = None;
                    let owner = scoped.clone();
                    tx.pick_save_file(
                        rune::file_dialog::FileDialogOptions {
                            file_name: Some(filename),
                            ..Default::default()
                        },
                        move |state: &mut S, result, _| {
                            let Some(panel) = owner.get(state) else {
                                return;
                            };
                            if panel.reader.workflow.export.picking != Some(epoch) {
                                return;
                            }
                            panel.reader.workflow.export.picking = None;
                            match result {
                                Ok(Some(file)) => {
                                    let rx = platform::write_picked_file(
                                        file,
                                        Arc::new(svg.into_bytes()),
                                        panel.wake.clone(),
                                    );
                                    panel.reader.workflow.export.write_flight = Some((epoch, rx));
                                }
                                Ok(None) => {
                                    panel.reader.workflow.export.notice = None;
                                }
                                Err(_) => {
                                    panel.reader.workflow.export.notice =
                                        Some(ExportNotice::Failed);
                                }
                            }
                            panel.wake();
                        },
                    );
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = (scoped, tx, epoch);
                    self.notice = Some(
                        if crate::platform::attachment_export_available()
                            && crate::platform::download_file(&filename, svg.as_bytes()).is_ok()
                        {
                            ExportNotice::SavedSvg
                        } else {
                            ExportNotice::Failed
                        },
                    );
                }
            }
            Err(MermaidSvgError::Loading) => {
                self.pending_web_svg = Some(PendingWebSvg {
                    source,
                    filename,
                    started_gen: mermaid_web_ready_generation(),
                    retries: 0,
                });
                self.notice = Some(ExportNotice::LoadingSvg);
            }
            Err(MermaidSvgError::TooLarge) => {
                self.notice = Some(ExportNotice::TooLarge);
            }
            Err(MermaidSvgError::Failed) => {
                self.notice = Some(ExportNotice::Failed);
            }
        }
    }

    pub(in crate::missions::reader) fn download_ready_svg(&mut self) {
        let Some((filename, bytes)) = self.ready_web_svg.take() else {
            return;
        };
        #[cfg(target_arch = "wasm32")]
        {
            self.notice = Some(
                if crate::platform::attachment_export_available()
                    && crate::platform::download_file(&filename, &bytes).is_ok()
                {
                    ExportNotice::SavedSvg
                } else {
                    ExportNotice::Failed
                },
            );
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let _ = (filename, bytes);
            self.notice = None;
        }
    }

    pub(in crate::missions::reader) fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(pending) = &mut self.pending_web_svg {
            let current_gen = mermaid_web_ready_generation();
            if current_gen != pending.started_gen {
                match mermaid_svg(&pending.source) {
                    Ok(svg) => {
                        let pending = self.pending_web_svg.take().expect("pending checked");
                        self.ready_web_svg = Some((pending.filename, svg.into_bytes()));
                        self.notice = Some(ExportNotice::SvgReady);
                        changed = true;
                    }
                    Err(MermaidSvgError::Loading) => {
                        pending.started_gen = current_gen;
                        pending.retries = pending.retries.saturating_add(1);
                        if pending.retries >= MAX_WEB_SVG_RETRIES {
                            self.pending_web_svg = None;
                            self.notice = Some(ExportNotice::Failed);
                            changed = true;
                        }
                    }
                    Err(MermaidSvgError::TooLarge) => {
                        self.pending_web_svg = None;
                        self.notice = Some(ExportNotice::TooLarge);
                        changed = true;
                    }
                    Err(MermaidSvgError::Failed) => {
                        self.pending_web_svg = None;
                        self.notice = Some(ExportNotice::Failed);
                        changed = true;
                    }
                }
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some((epoch, rx)) = &self.write_flight {
            let outcome = match rx.try_recv() {
                Ok(ok) => Some(ok),
                Err(TryRecvError::Closed) => Some(false),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(ok) = outcome {
                let epoch = *epoch;
                self.write_flight = None;
                if epoch == self.generation {
                    self.notice = Some(if ok {
                        ExportNotice::SavedSvg
                    } else {
                        ExportNotice::Failed
                    });
                    changed = true;
                }
            }
        }
        changed
    }

    pub(in crate::missions::reader) fn render_export_notice(&self) -> Option<El> {
        let notice = self.notice?;
        let key = match notice {
            ExportNotice::CopiedMermaid => "missions.workflow.export.copiedMermaid",
            ExportNotice::LoadingSvg => "missions.workflow.export.svgLoading",
            ExportNotice::SvgReady => "missions.workflow.export.svgReady",
            ExportNotice::SavedSvg => "missions.workflow.export.svgSaved",
            ExportNotice::TooLarge => "missions.workflow.export.svgTooLarge",
            ExportNotice::Failed => "missions.workflow.export.svgFailed",
        };
        let el = match notice {
            ExportNotice::CopiedMermaid
            | ExportNotice::LoadingSvg
            | ExportNotice::SvgReady
            | ExportNotice::SavedSvg => feedback::status_note(t(key)).key("workflow-export-notice"),
            ExportNotice::TooLarge => {
                mtheme::callout(t(key), CalloutTone::Warning, "alert").key("workflow-export-notice")
            }
            ExportNotice::Failed => {
                mtheme::callout(t(key), CalloutTone::Danger, "alert").key("workflow-export-notice")
            }
        };
        Some(el)
    }
}

#[cfg(test)]
mod tests;
