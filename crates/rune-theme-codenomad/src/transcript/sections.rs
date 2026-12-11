use super::{
    tool_parts::{ToolStatus, tool_status},
    typography::{
        HEADER_BAR_MIN_HEIGHT, duration_font, focus_outline, header_label_font, header_mono,
        header_title_font, header_type_font, hover_actions,
    },
};
use crate::{
    Length, Space,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{El, Tx, col, row, text};
use std::rc::Rc;

pub fn io_section_header<S: 'static>(
    toggle_key: String,
    title: &str,
    expanded: bool,
    action_el: Option<El>,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let toggle = row()
        .key(toggle_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .on_press(move |s: &mut S, tx: &mut rune::Tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(crate::disclosure::transcript_chevron(expanded))
        .child(
            text(title)
                .font(header_label_font())
                .color(t.color("text-secondary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    row()
        .w_full()
        .items_center()
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .pr(t.space(Space::Xs).px())
        .child(toggle)
        .children(action_el)
}

pub fn io_section_label(title: &str, error: bool, action_el: Option<El>) -> El {
    let t = tokens(dark());
    row()
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(
            text(title)
                .font(header_label_font())
                .color(t.color(if error {
                    "status-error"
                } else {
                    "text-secondary"
                }))
                .grow(1.0)
                .truncate(),
        )
        .children(action_el)
}

pub fn nested_tool_header<S: 'static>(
    toggle_key: Option<String>,
    name: &str,
    expanded: bool,
    status: ToolStatus,
    status_label: &str,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let badge = tool_status(status, status_label);
    let Some(key) = toggle_key else {
        return row()
            .w_full()
            .min_h(HEADER_BAR_MIN_HEIGHT)
            .items_center()
            .gap(t.space(Space::Xs).px())
            .px(t.space(Space::Sm).px())
            .child(
                text(name)
                    .font(header_title_font())
                    .color(t.color("message-part-header-title"))
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
            .child(badge);
    };
    let (outline, _) = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    row()
        .key(key)
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .on_press(move |s: &mut S, tx: &mut rune::Tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(crate::disclosure::transcript_chevron(expanded))
        .child(
            text(name)
                .font(header_title_font())
                .color(t.color("message-part-header-title"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(badge)
}

#[allow(clippy::too_many_arguments)]
pub fn group_header<S: 'static>(
    toggle_key: String,
    label: &str,
    detail: Option<El>,
    meta: Vec<String>,
    expanded: bool,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    group_header_with_actions(
        toggle_key,
        None,
        label,
        detail,
        meta,
        Vec::new(),
        false,
        false,
        expanded,
        disabled,
        press,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn group_header_with_actions<S: 'static>(
    toggle_key: String,
    agent_meta: Option<&str>,
    label: &str,
    detail: Option<El>,
    meta: Vec<String>,
    actions: Vec<El>,
    reveal_actions: bool,
    running: bool,
    expanded: bool,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let spinner_key = running.then(|| format!("{toggle_key}-spinner"));
    let mut trigger = row()
        .key(toggle_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .pr(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .disabled(disabled)
        .focusable(!disabled)
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .child(crate::disclosure::transcript_chevron(expanded))
        .children(spinner_key.map(|spinner_key| {
            crate::loading::LoadingIndicator::spinner()
                .size(crate::loading::LoaderSize::Icon)
                .color(t.color("text-secondary"))
                .key(spinner_key)
                .build()
        }));
    if let Some(meta) = agent_meta.map(str::trim).filter(|m| !m.is_empty()) {
        trigger = trigger.child(
            text(format!("· {meta}"))
                .font(header_title_font())
                .color(t.color("text-muted"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    }
    if !label.is_empty() {
        trigger = trigger.child(
            text(label)
                .font(header_type_font())
                .color(t.color("message-part-header-type")),
        );
    }
    trigger = trigger.children(detail);
    for item in meta {
        trigger = trigger.child(
            text(format!("· {item}"))
                .font(duration_font())
                .color(t.color("text-muted")),
        );
    }
    let trigger = if disabled {
        trigger
    } else {
        trigger
            .on_press(move |s: &mut S, tx: &mut rune::Tx| on_press(s, tx))
            .on_key(layout::enter_action(action))
    };
    row()
        .w_full()
        .items_center()
        .gap(t.space(Space::Xxs).px())
        .pr(t.space(Space::Md).px())
        .hover(t.color("message-part-hover"))
        .hover_group()
        .child(trigger)
        .children((!actions.is_empty()).then(|| hover_actions(actions, reveal_actions)))
}

#[allow(clippy::too_many_arguments)]
pub fn patch_file_card<S: 'static>(
    card_key: String,
    toggle: Option<(String, String, bool, Box<dyn Fn(&mut S)>)>,
    heading: El,
    stats: Option<(usize, usize)>,
    body: Option<El>,
    diagnostics: Option<El>,
) -> El {
    let t = tokens(dark());
    let (outline, _) = focus_outline();
    let mut header = row()
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout();
    if let Some((toggle_key, toggle_label, expanded, press)) = toggle {
        let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
        let on_press = action.clone();
        let toggle_side = if layout::touch_controls() {
            t.length(Length::TouchTarget).px()
        } else {
            20.0
        };
        header = header.child(
            row()
                .key(toggle_key)
                .size(toggle_side, toggle_side)
                .center()
                .role("button")
                .label(toggle_label)
                .expanded(expanded)
                .focusable(true)
                .hover(t.color("message-part-hover"))
                .focus_ring(outline, -outline, t.color("focus-ring-color"))
                .on_press(move |s: &mut S, tx: &mut rune::Tx| on_press(s, tx))
                .on_key(layout::enter_action(action))
                .child(crate::disclosure::transcript_chevron(expanded)),
        );
    }
    header = header.child(
        row()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .items_center()
            .child(heading),
    );
    if let Some((additions, deletions)) = stats
        && (additions > 0 || deletions > 0)
    {
        let mut counts = row().items_center().gap(t.space(Space::Xs).px());
        if additions > 0 {
            counts = counts.child(
                text(format!("+{additions}"))
                    .font(header_mono())
                    .color(t.color("status-success")),
            );
        }
        if deletions > 0 {
            counts = counts.child(
                text(format!("-{deletions}"))
                    .font(header_mono())
                    .color(t.color("status-error")),
            );
        }
        header = header.child(counts);
    }
    let body_el = body.map(|body| {
        col()
            .w_full()
            .pad(Space::Sm)
            .separate(Space::Sm)
            .child(body)
    });
    let diag_el = diagnostics.map(|diag| {
        col()
            .w_full()
            .px(t.space(Space::Sm).px())
            .pb(t.space(Space::Sm).px())
            .child(diag)
    });
    crate::card::Card::transparent()
        .key(card_key)
        .pad_style(crate::card::CardPadding::None)
        .no_gap()
        .child(header)
        .maybe_child(body_el)
        .maybe_child(diag_el)
        .build()
}

pub fn code_block_frame(language: Option<&str>, actions: Vec<El>, body: El) -> El {
    let t = tokens(dark());
    let label = language
        .filter(|lang| !lang.trim().is_empty())
        .map(str::to_ascii_uppercase);
    let header = row()
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Sm).px())
        .pr(t.space(Space::Xs).px())
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(
            text(label.unwrap_or_default())
                .font(header_label_font())
                .color(t.color("text-primary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .children(actions);
    crate::card::framed(crate::card::CardSurface::Transparent, header, body)
}

pub fn diff_frame(aria_label: &str, title: Option<&str>, actions: Vec<El>, body: El) -> El {
    let t = tokens(dark());
    let header = row()
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Sm).px())
        .pr(t.space(Space::Xs).px())
        .role("group")
        .label(aria_label)
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(
            text(title.unwrap_or_default())
                .font(header_label_font())
                .color(t.color("text-primary"))
                .literal_direction()
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .children(actions);
    crate::card::framed(crate::card::CardSurface::Transparent, header, body)
}
