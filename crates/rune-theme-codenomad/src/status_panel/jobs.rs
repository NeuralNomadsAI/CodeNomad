//! Right-panel Status: read-only non-shell session background jobs rows.
//!
//! Renders bounded, keyboard-focusable, RTL-aware status cards on `--surface-inset`
//! with semantic status badges, real `rune_kit::Progress` bars only when determinate
//! progress is reported, optional phase/message details and ETA, and zero stop/cancel
//! controls.

use crate::{
    Length, Space, TextRole,
    button::{Button, ControlSize},
    card::subtle_border_color,
    chip::{Chip, ChipTone},
    feedback, kit,
    layout::{self, Layout},
    list_row::{RowFocusRing, apply_focus_ring},
    loading, tokens,
};
use rune::{El, TextStyle, Tx, col, row, text};

const PROGRESS_BAR_HEIGHT: f32 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobRowTone {
    Running,
    Completed,
    Error,
    Cancelled,
}

impl JobRowTone {
    fn chip_tone(self) -> ChipTone {
        match self {
            Self::Running => ChipTone::Working,
            Self::Completed => ChipTone::Success,
            Self::Error => ChipTone::Danger,
            Self::Cancelled => ChipTone::Stopped,
        }
    }

    fn bar_color_token(self) -> &'static str {
        match self {
            Self::Running => "accent-primary",
            Self::Completed => "status-success",
            Self::Error => "status-error",
            Self::Cancelled => "text-muted",
        }
    }
}

pub struct JobRow<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub kind_label: Option<&'a str>,
    pub status_label: &'a str,
    pub tone: JobRowTone,
    /// Real determinate ratio in `0.0..=1.0`, `None` when progress is absent or unknown.
    pub progress_ratio: Option<f32>,
    /// Real progress text (for example `"45%"` or `"3/10 · 30%"`), `None` when absent.
    pub progress_text: Option<&'a str>,
    /// Accessible name for the progress bar when `progress_ratio` is `Some`.
    pub progress_label: Option<&'a str>,
    /// Optional single-line phase / message summary.
    pub detail: Option<&'a str>,
    /// Optional remaining ETA text, shown only while running and available.
    pub eta: Option<&'a str>,
    /// Hover / focus tooltip heading (full bounded title).
    pub tooltip_heading: &'a str,
    /// Hover / focus tooltip body (full bounded details).
    pub tooltip_detail: &'a str,
}

pub fn jobs_list(label: &str, busy: bool, children: impl IntoIterator<Item = El>) -> El {
    col()
        .key("status-jobs-list")
        .full_width()
        .separate(Space::Xs)
        .role("list")
        .label(label)
        .busy(busy)
        .children(children)
}

pub fn jobs_loading(message: &str) -> El {
    loading::status(message).key("status-jobs-loading")
}

pub fn jobs_overflow_note(message: &str) -> El {
    feedback::inline_status(message).key("status-jobs-more")
}

pub fn jobs_error_row<S: 'static>(
    message: &str,
    retry: Option<(&str, bool, impl Fn(&mut S, &mut Tx) + 'static)>,
) -> El {
    let error_el = feedback::inline_error(message).key("status-jobs-error");
    let Some((retry_label, disabled, on_retry)) = retry else {
        return error_el;
    };
    let retry_btn = Button::<S>::secondary(retry_label)
        .control_size(if layout::touch_controls() {
            ControlSize::Large
        } else {
            ControlSize::Small
        })
        .disabled(disabled)
        .key("status-jobs-retry")
        .on_press_tx(on_retry)
        .build();
    layout::action_row()
        .key("status-jobs-error-row")
        .child(error_el.shrink().min_w(0.0))
        .child(retry_btn)
}

fn compact_badge(label: &str, tone: ChipTone, dark: bool) -> El {
    let t = tokens(dark);
    let badge_font = TextStyle::new(10.0, t.number("font-weight-medium").px());
    Chip::new(label)
        .tone(tone)
        .padding(t.space(Space::Xs).px() + 2.0, 2.0)
        .font(badge_font)
        .build()
}

fn accessible_row_label(job: &JobRow<'_>) -> String {
    let mut parts = Vec::with_capacity(5);
    parts.push(job.title);
    if let Some(kind) = job.kind_label.filter(|s| !s.is_empty()) {
        parts.push(kind);
    }
    parts.push(job.status_label);
    if let Some(progress) = job.progress_text.filter(|s| !s.is_empty()) {
        parts.push(progress);
    }
    if let Some(eta) = job.eta.filter(|s| !s.is_empty()) {
        parts.push(eta);
    }
    parts.join(" · ")
}

/// Renders one read-only background job card with optional determinate progress bar,
/// detail line, ETA, and hover/focus passive tooltip.
pub fn job_row<S: 'static>(job: JobRow<'_>) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = &*kit(dark);
    let row_key = format!("status-job-row-{}", job.id);

    let status_badge = compact_badge(job.status_label, job.tone.chip_tone(), dark)
        .key(format!("status-job-badge-{}", job.id))
        .a11y_hidden();

    let kind_badge = job.kind_label.filter(|s| !s.is_empty()).map(|kind| {
        compact_badge(kind, ChipTone::Metadata, dark)
            .key(format!("status-job-kind-{}", job.id))
            .a11y_hidden()
    });

    let title_el = text(job.title)
        .text_role(TextRole::Small)
        .color(t.color("text-primary"))
        .content_direction()
        .truncate()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .a11y_hidden();

    let top_row = row()
        .full_width()
        .items_center()
        .flex_wrap()
        .gap(t.space(Space::Xs).px())
        .child(status_badge)
        .children(kind_badge)
        .child(title_el);

    let progress_bar = job
        .progress_ratio
        .filter(|ratio| ratio.is_finite())
        .map(|ratio| {
            let clamped = ratio.clamp(0.0, 1.0);
            let mut progress = rune_kit::Progress::new(Some(clamped))
                .height(PROGRESS_BAR_HEIGHT)
                .color(t.color(job.tone.bar_color_token()))
                .track_color(t.color("surface-control"));
            if let Some(vt) = job.progress_text.filter(|s| !s.is_empty()) {
                progress = progress.value_text(vt);
            }
            progress
                .build(k)
                .key(format!("status-job-progress-{}", job.id))
                .label(job.progress_label.unwrap_or(job.title))
                .full_width()
        });

    let detail = job.detail.filter(|s| !s.is_empty());
    let progress_text = job.progress_text.filter(|s| !s.is_empty());
    let eta = job.eta.filter(|s| !s.is_empty());
    let meta_row = (detail.is_some() || progress_text.is_some() || eta.is_some()).then(|| {
        let mut line = row()
            .full_width()
            .items_center()
            .flex_wrap()
            .justify_between()
            .gap(t.space(Space::Xs).px());
        if let Some(detail_text) = detail {
            line = line.child(
                text(detail_text)
                    .key(format!("status-job-detail-{}", job.id))
                    .text_role(TextRole::Small)
                    .color(t.color("text-secondary"))
                    .content_direction()
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .a11y_hidden(),
            );
        }
        if progress_text.is_some() || eta.is_some() {
            let mut metrics = row().items_center().gap(t.space(Space::Xs).px());
            if let Some(pt) = progress_text {
                metrics = metrics.child(
                    text(pt)
                        .key(format!("status-job-progress-text-{}", job.id))
                        .text_role(TextRole::Small)
                        .color(t.color("text-muted"))
                        .a11y_hidden(),
                );
            }
            if let Some(eta_text) = eta {
                metrics = metrics.child(
                    text(eta_text)
                        .key(format!("status-job-eta-{}", job.id))
                        .text_role(TextRole::Small)
                        .color(t.color("text-muted"))
                        .a11y_hidden(),
                );
            }
            line = line.child(metrics);
        }
        line
    });

    let min_h = if layout::touch_controls() {
        t.length(Length::TouchTarget).px()
    } else {
        0.0
    };
    let a11y_label = accessible_row_label(&job);
    let a11y_description = detail.unwrap_or("");

    let card = apply_focus_ring(
        col()
            .key(&row_key)
            .full_width()
            .min_w(0.0)
            .min_h(min_h)
            .px(t.space(Space::Sm).px())
            .py(t.space(Space::Xs).px())
            .gap(t.space(Space::Xs).px())
            .fill(t.color("surface-inset"))
            .border(1.0, subtle_border_color(dark))
            .border_layout()
            .focusable(true)
            .role("listitem")
            .label(a11y_label)
            .description(a11y_description)
            .child(top_row)
            .children(progress_bar)
            .children(meta_row),
        dark,
        RowFocusRing::Default,
    );

    super::overlays::passive_summary::<S>(&row_key, card, job.tooltip_heading, job.tooltip_detail)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status_panel::{Hints, collect_overlays};
    use rune::{Env, Runtime, rune_json::Value};

    fn collect_roles<'a>(node: &'a Value, role: &str, out: &mut Vec<&'a Value>) {
        if node.get("role").and_then(Value::as_str) == Some(role) {
            out.push(node);
        }
        for child in node
            .get("children")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            collect_roles(child, role, out);
        }
    }

    #[test]
    fn job_rows_are_read_only_expose_real_progress_only_and_support_touch_and_rtl() {
        let hints = Hints::default();
        let render = move |_: &(), cx: &mut rune::Cx<()>| {
            layout::render(cx, |_| {
                layout::with_touch_controls(true, || {
                    let (content, overlays) = collect_overlays(&hints, || {
                        jobs_list(
                            "משימות רקע",
                            false,
                            [
                                job_row::<()>(JobRow {
                                    id: "job_det",
                                    title: "Audit module",
                                    kind_label: Some("Subagent"),
                                    status_label: "Running",
                                    tone: JobRowTone::Running,
                                    progress_ratio: Some(0.25),
                                    progress_text: Some("25%"),
                                    progress_label: Some("Progress for Audit module"),
                                    detail: Some("scanning · 3 files"),
                                    eta: Some("~5s left"),
                                    tooltip_heading: "Audit module",
                                    tooltip_detail: "scanning · 3 files",
                                }),
                                job_row::<()>(JobRow {
                                    id: "job_bare",
                                    title: "Code Mode",
                                    kind_label: None,
                                    status_label: "Running",
                                    tone: JobRowTone::Running,
                                    progress_ratio: None,
                                    progress_text: None,
                                    progress_label: None,
                                    detail: None,
                                    eta: None,
                                    tooltip_heading: "Code Mode",
                                    tooltip_detail: "Running",
                                }),
                            ],
                        )
                        .locale_direction("he")
                    });
                    layout::with_overlays(content, overlays)
                })
            })
        };

        let mut rt = Runtime::new((), render, (320.0, 480.0), Env::new(true, 1.0));
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let mut buttons = Vec::new();
        collect_roles(&tree, "button", &mut buttons);
        assert!(
            buttons.is_empty(),
            "read-only jobs list must expose zero stop/cancel buttons: {buttons:?}"
        );

        let mut bars = Vec::new();
        collect_roles(&tree, "progress-indicator", &mut bars);
        assert_eq!(
            bars.len(),
            1,
            "only the determinate job must expose a progress indicator"
        );
        assert_eq!(bars[0]["name"], "Progress for Audit module");
        assert_eq!(bars[0]["value"], "25%");

        let mut items = Vec::new();
        collect_roles(&tree, "listitem", &mut items);
        assert_eq!(items.len(), 2);
        let bare_name = items[1]["name"].as_str().unwrap_or_default();
        assert!(
            !bare_name.contains("0%"),
            "missing progress must never fabricate 0%: {bare_name}"
        );

        let touch_min = tokens(true).length(Length::TouchTarget).px();
        let bare_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("status-job-row-job_bare"))
            .expect("bare job row element");
        assert!(
            bare_el.target[3] >= touch_min - 0.5,
            "touch job row height {} must meet touch target {touch_min}",
            bare_el.target[3]
        );

        // Keyboard focus reveals the passive tooltip overlay outside the list clip.
        rt.update(|_, tx| tx.focus("status-job-row-job_det", true));
        rt.frame(0.05);
        rt.frame(0.06);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.key.as_deref() == Some("status-job-row-job_det-content")),
            "keyboard focus must reveal the job row tooltip"
        );
    }
}
