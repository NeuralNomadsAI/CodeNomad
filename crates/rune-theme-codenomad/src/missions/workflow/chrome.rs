//! Compact workflow header (breadcrumbs + 1-line plan note), camera toolbar, and responsive
//! `SplitPane` shell keeping scrollbars off the canvas and `.hover_scrollbar()` vertical on the
//! inspector drawer only.
use super::{
    super::{
        ActionTone, CHEVRON_RIGHT, COPY, DOWNLOAD, MAXIMIZE_2, MINUS, PLUS, SCAN, StatusTone,
        status_badge, toolbar_icon_button,
    },
    WORKFLOW_METRICS,
};
use crate::{
    Space, TextRole,
    kit::kit,
    layout::{Layout, dark},
    primitives::TxAction,
    segmented::{SegmentedActivation, kit_fit},
    tokens,
    window_control::{CloseKind, close_button},
};
use rune::{El, Tx, col, icon, row, text};
use rune_kit::SplitPane;

/// One step in the sub-Mission breadcrumb trail above the workflow canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkflowBreadcrumb {
    pub id: String,
    pub label: String,
    pub current: bool,
}

/// Labels for the compact camera toolbar (`-`, `%`, `+`, fit, box zoom).
#[derive(Clone, Debug)]
pub struct WorkflowCameraLabels {
    pub toolbar: String,
    pub zoom_out: String,
    pub zoom_in: String,
    pub fit: String,
    pub box_zoom: String,
}

/// Labels for the compact export toolbar (copy Mermaid text, export standalone SVG).
#[derive(Clone, Debug)]
pub struct WorkflowExportLabels {
    pub toolbar: String,
    pub copy_mermaid: String,
    pub export_svg: String,
    pub download_svg: String,
}

/// Compact header strip above the workflow canvas: optional breadcrumb trail (shown when inside a
/// sub-Mission), caller-supplied toolbar controls, and optional 1-line `plan_note` banner.
pub fn workflow_header<S: 'static>(
    breadcrumbs: &[WorkflowBreadcrumb],
    plan_note: Option<&str>,
    leading_controls: impl IntoIterator<Item = El>,
    trailing_controls: impl IntoIterator<Item = El>,
    on_breadcrumb: impl Fn(&mut S, String, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    let mut header = col()
        .full_width()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .separate(Space::Xxs)
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"));

    if breadcrumbs.len() > 1 {
        let on_breadcrumb = std::rc::Rc::new(on_breadcrumb);
        let touch = crate::layout::touch_controls();
        let crumb_px = if touch { t.space(Space::Xs).px() } else { 2.0 };
        let crumb_py = if touch { t.space(Space::Xs).px() } else { 1.0 };
        let crumb_min_h = if touch { 32.0 } else { 0.0 };
        let mut trail = row()
            .key("mission-workflow-breadcrumbs")
            .full_width()
            .min_w(0.0)
            .center_y()
            .gap(t.space(Space::Xxs).px());
        for (idx, crumb) in breadcrumbs.iter().enumerate() {
            if idx > 0 {
                trail = trail.child(
                    icon(&CHEVRON_RIGHT, 12.0)
                        .color(t.color("text-muted"))
                        .mirror_in_rtl()
                        .a11y_hidden(),
                );
            }
            if crumb.current {
                trail = trail.child(
                    text(&crumb.label)
                        .key(format!("workflow-crumb-{}", crumb.id))
                        .font(t.text_tight(TextRole::Caption))
                        .color(t.color("text-primary"))
                        .truncate()
                        .shrink()
                        .min_w(0.0),
                );
            } else {
                let cb = on_breadcrumb.clone();
                let id = crumb.id.clone();
                let press: TxAction<S> = std::rc::Rc::new(move |s, tx| cb(s, id.clone(), tx));
                let on_key = crate::primitives::enter_or_space_action(press.clone());
                trail = trail.child(
                    row()
                        .key(format!("workflow-crumb-{}", crumb.id))
                        .role("button")
                        .label(&crumb.label)
                        .focusable(true)
                        .cursor(rune::Cursor::Pointer)
                        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
                        .px(crumb_px)
                        .py(crumb_py)
                        .min_h(crumb_min_h)
                        .center_y()
                        .hover_fill(t.color("surface-inset"))
                        .radius(t.number("radius-sm").px())
                        .on_press(move |s: &mut S, tx: &mut Tx| press(s, tx))
                        .on_key(on_key)
                        .child(
                            text(&crumb.label)
                                .font(t.text_tight(TextRole::Caption))
                                .color(t.color("text-secondary"))
                                .truncate(),
                        )
                        .shrink()
                        .min_w(0.0),
                );
            }
        }
        header = header.child(trail);
    }

    let leading: Vec<El> = leading_controls.into_iter().collect();
    let trailing: Vec<El> = trailing_controls.into_iter().collect();
    if !leading.is_empty() || !trailing.is_empty() {
        let mut controls = row()
            .key("mission-workflow-controls")
            .full_width()
            .min_w(0.0)
            .flex_wrap()
            .center_y()
            .gap(t.space(Space::Xs).px());
        controls = if leading.is_empty() {
            controls.justify_end()
        } else {
            controls.justify_between()
        };
        if !leading.is_empty() {
            controls = controls.child(
                row()
                    .shrink()
                    .min_w(0.0)
                    .center_y()
                    .flex_wrap()
                    .gap(t.space(Space::Xs).px())
                    .children(leading),
            );
        }
        if !trailing.is_empty() {
            controls = controls.child(
                row()
                    .shrink()
                    .min_w(0.0)
                    .center_y()
                    .flex_wrap()
                    .gap(t.space(Space::Xs).px())
                    .children(trailing),
            );
        }
        header = header.child(controls);
    }

    if let Some(note) = plan_note.map(str::trim).filter(|s| !s.is_empty()) {
        header = header.child(
            text(note)
                .key("mission-workflow-plan-note")
                .font(t.text_tight(TextRole::Caption))
                .color(t.color("text-muted"))
                .truncate()
                .help(note),
        );
    }
    header
}

/// Compact camera toolbar (`-`, zoom %, `+`, fit graph, one-shot box zoom toggle).
pub fn workflow_camera_bar<S: 'static>(
    labels: &WorkflowCameraLabels,
    zoom_percent: u32,
    box_zoom_active: bool,
    on_zoom_out: impl Fn(&mut S, &mut Tx) + 'static,
    on_zoom_in: impl Fn(&mut S, &mut Tx) + 'static,
    on_fit: impl Fn(&mut S, &mut Tx) + 'static,
    on_toggle_box_zoom: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark());
    row()
        .key("mission-workflow-camera-bar")
        .role("toolbar")
        .label(&labels.toolbar)
        .center_y()
        .gap(2.0)
        .child(
            toolbar_icon_button(
                &MINUS,
                &labels.zoom_out,
                ActionTone::Neutral,
                false,
                false,
                None,
                on_zoom_out,
            )
            .key("workflow-zoom-out"),
        )
        .child(
            text(format!("{zoom_percent}%"))
                .key("workflow-zoom-percent")
                .font(t.text_tight(TextRole::Caption))
                .color(t.color("text-secondary"))
                .px(t.space(Space::Xxs).px())
                .shrink(),
        )
        .child(
            toolbar_icon_button(
                &PLUS,
                &labels.zoom_in,
                ActionTone::Neutral,
                false,
                false,
                None,
                on_zoom_in,
            )
            .key("workflow-zoom-in"),
        )
        .child(
            toolbar_icon_button(
                &MAXIMIZE_2,
                &labels.fit,
                ActionTone::Neutral,
                false,
                false,
                None,
                on_fit,
            )
            .key("workflow-zoom-fit"),
        )
        .child(
            toolbar_icon_button(
                &SCAN,
                &labels.box_zoom,
                ActionTone::Neutral,
                false,
                false,
                Some(box_zoom_active),
                on_toggle_box_zoom,
            )
            .key("workflow-box-zoom"),
        )
}

/// Compact export toolbar (copy Mermaid text, export standalone SVG, and web ready-download trigger).
pub fn workflow_export_bar<S: 'static>(
    labels: &WorkflowExportLabels,
    svg_busy: bool,
    svg_ready: bool,
    on_copy_mermaid: impl Fn(&mut S, &mut Tx) + 'static,
    on_export_svg: impl Fn(&mut S, &mut Tx) + 'static,
    on_download_ready: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let mut bar = row()
        .key("mission-workflow-export-bar")
        .role("toolbar")
        .label(&labels.toolbar)
        .center_y()
        .gap(2.0)
        .child(
            toolbar_icon_button(
                &COPY,
                &labels.copy_mermaid,
                ActionTone::Neutral,
                false,
                false,
                None,
                on_copy_mermaid,
            )
            .key("workflow-export-mermaid"),
        )
        .child(
            toolbar_icon_button(
                &DOWNLOAD,
                &labels.export_svg,
                ActionTone::Neutral,
                svg_busy,
                false,
                None,
                on_export_svg,
            )
            .key("workflow-export-svg"),
        );
    if svg_ready {
        bar = bar.child(
            crate::button::Button::primary(&labels.download_svg)
                .control_size(crate::button::ControlSize::Small)
                .key("workflow-export-svg-ready")
                .on_press_tx(on_download_ready)
                .build(),
        );
    }
    bar
}

/// Responsive `SplitPane` shell pairing the scrollbar-free workflow canvas with an optional
/// vertical inspector drawer (`.hover_scrollbar()` on the drawer body only).
pub fn workflow_shell<S: 'static>(
    canvas: El,
    drawer: Option<El>,
    viewport: [f32; 2],
    split_ratio: f32,
    divider_label: &str,
    on_split_change: impl Fn(&mut S, f32, &mut Tx) + 'static,
) -> El {
    let shell = col()
        .key("mission-workflow-shell")
        .full_width()
        .remaining()
        .min_w(0.0)
        .min_h(0.0);
    let Some(drawer_body) = drawer else {
        return shell.child(canvas);
    };
    let is_dark = dark();
    let t = tokens(is_dark);
    let drawer_pane = col()
        .key("mission-workflow-drawer")
        .full_width()
        .full_height()
        .min_w(0.0)
        .min_h(0.0)
        .fill(t.color("surface-secondary"))
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .child(drawer_body)
        .hover_scrollbar();

    let clamped = split_ratio.clamp(0.2, 0.85);
    let split = if WORKFLOW_METRICS.is_wide(viewport) {
        SplitPane::horizontal(clamped, canvas, drawer_pane).min_sizes(
            WORKFLOW_METRICS.canvas_min_width,
            WORKFLOW_METRICS.drawer_min_width,
        )
    } else {
        SplitPane::vertical(clamped, canvas, drawer_pane).min_sizes(
            WORKFLOW_METRICS.canvas_min_height,
            WORKFLOW_METRICS.drawer_min_height,
        )
    };
    let split = if crate::layout::touch_controls() {
        split.handle_hit_slop(12.0)
    } else {
        split
    };
    let reset_change = std::rc::Rc::new(on_split_change);
    let drag_change = reset_change.clone();
    shell.child(
        split
            .key("mission-workflow-split")
            .handle_key("mission-workflow-split-handle")
            .tab_stop(true)
            .label(divider_label)
            .divider_color(t.color("border-base"))
            .hover_color(t.color("border-strong"))
            .active_color(t.color("accent-primary"))
            .on_change_tx(move |s: &mut S, ratio, tx| drag_change(s, ratio, tx))
            .on_double_press_tx(move |s: &mut S, tx| {
                reset_change(s, WORKFLOW_METRICS.default_split_ratio, tx);
            })
            .build(&kit(is_dark)),
    )
}

/// Compact segmented switch toggling collapsed vs expanded loop rendering in the workflow header.
pub fn workflow_loop_switch<S: 'static>(
    label: &str,
    options: [&str; 2],
    selected: usize,
    locale: &str,
    choose: impl Fn(&mut S, usize, &mut Tx) + 'static,
) -> El {
    kit_fit(
        Some("mission-workflow-loop-mode"),
        label,
        &options,
        Some(selected),
        false,
        SegmentedActivation::ExplicitCommit,
        Some(locale),
        choose,
    )
    .shrink()
}

/// Compact inspector drawer header + padded vertical body for the workflow `SplitPane`.
#[allow(clippy::too_many_arguments)]
pub fn workflow_drawer<S: 'static>(
    title: &str,
    status: Option<(&str, StatusTone)>,
    subtitle: Option<&str>,
    actions: impl IntoIterator<Item = El>,
    close_label: &str,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
    body: El,
) -> El {
    let t = tokens(dark());
    let title_size = t.number("font-size-base").px();
    let title_style = rune::TextStyle::new(title_size, t.number("font-weight-semibold").px())
        .lh(title_size * t.number("line-height-tight").px());
    let mut heading_row = row()
        .full_width()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(
            text(title)
                .font(title_style)
                .color(t.color("text-primary"))
                .role("heading")
                .help(title)
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    if let Some((status_label, status_tone)) = status {
        heading_row = heading_row.child(status_badge(status_label, status_tone).shrink());
    }
    let mut left = col()
        .remaining()
        .min_w(0.0)
        .separate(Space::Xxs)
        .child(heading_row);
    if let Some(sub) = subtitle.filter(|s| !s.is_empty()) {
        left = left.child(
            text(sub)
                .text_role(TextRole::Small)
                .color(t.color("text-secondary"))
                .help(sub)
                .truncate(),
        );
    }
    let header = row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .gap(t.space(Space::Xs).px())
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .child(left)
        .children(actions.into_iter().map(El::shrink))
        .child(
            close_button(CloseKind::Window, close_label, on_close)
                .key("mission-workflow-drawer-close"),
        );
    col()
        .full_width()
        .min_w(0.0)
        .child(header)
        .child(body.full_width().min_w(0.0).pad(Space::Sm))
}
