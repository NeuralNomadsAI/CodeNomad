//! Right-panel Status: read-only non-shell session background jobs rows and pagination.
//!
//! Renders bounded, keyboard-focusable, RTL-aware status cards on `--surface-inset`
//! with semantic status badges, real `rune_kit::Progress` bars only when determinate
//! progress is reported, optional phase/message details and ETA, shared pagination
//! controls for large lists, and zero stop/cancel controls.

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
use rune::{El, Key, Mods, TextStyle, Tx, col, row, text};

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

pub fn jobs_empty(message: &str) -> El {
    feedback::inline_status(message).key("status-jobs-empty")
}

#[allow(clippy::too_many_arguments)]
pub fn jobs_pagination<S: 'static>(
    page_label: &str,
    prev_label: &str,
    next_label: &str,
    has_prev: bool,
    has_next: bool,
    on_prev: impl Fn(&mut S, &mut Tx) + 'static,
    on_next: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let size = if layout::touch_controls() {
        ControlSize::Large
    } else {
        ControlSize::Small
    };
    let prev_btn = Button::<S>::secondary(prev_label)
        .control_size(size)
        .disabled(!has_prev)
        .key("status-jobs-page-prev")
        .on_press_tx(on_prev)
        .build();
    let next_btn = Button::<S>::secondary(next_label)
        .control_size(size)
        .disabled(!has_next)
        .key("status-jobs-page-next")
        .on_press_tx(on_next)
        .build();
    let status = text(page_label)
        .key("status-jobs-page-status")
        .text_role(TextRole::Small)
        .color(t.color("text-muted"))
        .role("status");
    row()
        .key("status-jobs-pagination")
        .full_width()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(t.space(Space::Xs).px())
        .child(prev_btn)
        .child(status)
        .child(next_btn)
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
    parts.push(if job.tooltip_heading.is_empty() {
        job.title
    } else {
        job.tooltip_heading
    });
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
    let a11y_description = if job.tooltip_detail.is_empty() {
        detail.unwrap_or("")
    } else {
        job.tooltip_detail
    };
    let hints = super::overlays::current_hints();

    let mut card = apply_focus_ring(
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

    if let Some(hints) = hints.clone() {
        let press_key = row_key.clone();
        card = card.on_press(move |_: &mut S, tx: &mut Tx| {
            hints.toggle(&press_key);
            if hints.pinned(&press_key) {
                tx.focus(&press_key, false);
            }
        });
    }

    let mut row_el = super::overlays::passive_summary::<S>(
        &row_key,
        card,
        job.tooltip_heading,
        job.tooltip_detail,
    );

    if let Some(hints) = hints {
        let key_id = row_key.clone();
        let scroll_id = format!("{row_key}-content-scroll");
        row_el = row_el.on_key(move |_: &mut S, event, tx| {
            if event.mods != Mods::default() {
                return false;
            }
            match &event.key {
                Key::Enter => {
                    if !tx.key_repeat() {
                        hints.toggle(&key_id);
                    }
                    true
                }
                Key::Text(ch) if ch == " " => {
                    if !tx.key_repeat() {
                        hints.toggle(&key_id);
                    }
                    true
                }
                Key::Escape if !tx.key_repeat() => hints.dismiss(),
                Key::Up | Key::PageUp if hints.pinned(&key_id) => {
                    tx.scroll_page(&scroll_id, -1);
                    true
                }
                Key::Down | Key::PageDown if hints.pinned(&key_id) => {
                    tx.scroll_page(&scroll_id, 1);
                    true
                }
                Key::Home if hints.pinned(&key_id) => {
                    tx.scroll_to_y(&scroll_id, 0.0);
                    true
                }
                Key::End if hints.pinned(&key_id) => {
                    tx.scroll_to_bottom_instant(&scroll_id);
                    true
                }
                _ => false,
            }
        });
    }

    row_el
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
        let render = move |page: &usize, cx: &mut rune::Cx<usize>| {
            let cur = *page;
            layout::render(cx, |_| {
                layout::with_touch_controls(true, || {
                    let (content, overlays) = collect_overlays(&hints, || {
                        col()
                            .full_width()
                            .separate(Space::Xs)
                            .child(jobs_list(
                                "משימות רקע",
                                false,
                                [
                                    job_row::<usize>(JobRow {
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
                                    job_row::<usize>(JobRow {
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
                            ))
                            .child(jobs_pagination(
                                &format!("עמוד {} מתוך 2", cur + 1),
                                "הדף הקודם",
                                "הדף הבא",
                                cur > 0,
                                cur < 1,
                                |p: &mut usize, _| *p = p.saturating_sub(1),
                                |p: &mut usize, _| *p = (*p + 1).min(1),
                            ))
                            .locale_direction("he")
                    });
                    layout::with_overlays(content, overlays)
                })
            })
        };

        let mut rt = Runtime::new(0usize, render, (320.0, 480.0), Env::new(true, 1.0));
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let list_node = find_key(&tree, "status-jobs-list").expect("jobs list node");
        let mut buttons = Vec::new();
        collect_roles(list_node, "button", &mut buttons);
        assert!(
            buttons.is_empty(),
            "read-only jobs list must expose zero stop/cancel buttons: {buttons:?}"
        );

        let mut bars = Vec::new();
        collect_roles(list_node, "progress-indicator", &mut bars);
        assert_eq!(
            bars.len(),
            1,
            "only the determinate job must expose a progress indicator"
        );
        assert_eq!(bars[0]["name"], "Progress for Audit module");
        assert_eq!(bars[0]["value"], "25%");

        let mut items = Vec::new();
        collect_roles(list_node, "listitem", &mut items);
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
        let next_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("status-jobs-page-next"))
            .expect("next page button");
        assert!(
            next_el.target[3] >= touch_min - 0.5,
            "touch pagination button height {} must meet touch target {touch_min}",
            next_el.target[3]
        );

        // Activating Next page updates the page state.
        let [x, y, w, h] = next_el.target;
        rt.pointer_down(x + w * 0.5, y + h * 0.5);
        rt.pointer_up(x + w * 0.5, y + h * 0.5);
        rt.frame(0.02);
        assert_eq!(rt.state, 1);

        // Touch tap pins and dismisses the bounded details overlay for truncated titles/messages.
        let det_el = rt
            .elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("status-job-row-job_det"))
            .expect("determinate job row element");
        let [dx, dy, dw, dh] = det_el.target;
        let (tx_x, tx_y) = (dx + dw * 0.5, dy + dh * 0.5);
        rt.touch(1, rune::TouchPhase::Started, tx_x, tx_y, 0.05);
        rt.touch(1, rune::TouchPhase::Ended, tx_x, tx_y, 0.08);
        rt.frame(0.10);
        assert!(
            rt.elements().iter().any(
                |el| !el.exiting && el.key.as_deref() == Some("status-job-row-job_det-content")
            ),
            "touch tap must reveal the bounded job details overlay"
        );
        rt.touch(2, rune::TouchPhase::Started, tx_x, tx_y, 0.14);
        rt.touch(2, rune::TouchPhase::Ended, tx_x, tx_y, 0.17);
        rt.frame(0.20);
        assert!(
            rt.elements()
                .iter()
                .all(|el| el.exiting || el.key.as_deref() != Some("status-job-row-job_det-content")),
            "second touch tap must dismiss the job details overlay"
        );

        // Keyboard focus reveals the overlay, Escape dismisses it, and Enter reopens it.
        rt.update(|_, tx| tx.focus("status-job-row-job_det", true));
        rt.frame(0.25);
        rt.frame(0.26);
        assert!(
            rt.elements().iter().any(
                |el| !el.exiting && el.key.as_deref() == Some("status-job-row-job_det-content")
            ),
            "keyboard focus must reveal the job row tooltip"
        );
        let esc = rune::KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        rt.key(esc.clone());
        rt.key_up(esc);
        rt.frame(0.30);
        assert!(
            rt.elements()
                .iter()
                .all(|el| el.exiting || el.key.as_deref() != Some("status-job-row-job_det-content")),
            "Escape must dismiss the job details overlay"
        );
        let enter = rune::KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.key_up(enter);
        rt.frame(0.35);
        assert!(
            rt.elements().iter().any(
                |el| !el.exiting && el.key.as_deref() == Some("status-job-row-job_det-content")
            ),
            "Enter must toggle the bounded job details overlay open"
        );
    }

    fn find_key<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node.get("key").and_then(Value::as_str) == Some(key) {
            return Some(node);
        }
        node.get("children")
            .and_then(Value::as_array)?
            .iter()
            .find_map(|child| find_key(child, key))
    }
}
