use super::{
    tool_parts::{ToolStatus, tool_status_compact},
    typography::{
        HEADER_BAR_MIN_HEIGHT, duration_font, header_label_font, header_mono, header_title_font,
        header_type_font, reasoning_model_font,
    },
};
use crate::{
    Length, Space,
    layout::{self, Layout, dark},
    tokens,
};
use rune::{El, col, row, text};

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
    compact_status: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let badge = tool_status_compact(status, status_label, compact_status);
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
                    .color(t.color("text-primary"))
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            )
            .child(badge);
    };
    crate::disclosure::DisclosureHeader::new(expanded)
        .key(key)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .px(t.space(Space::Sm).px())
        .chevron(crate::disclosure::transcript_chevron(expanded))
        .child(
            text(name)
                .font(header_title_font())
                .color(t.color("text-primary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .child(badge)
        .on_toggle(press)
        .build()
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
    let spinner = running.then(|| {
        crate::loading::LoadingIndicator::spinner()
            .size(crate::loading::LoaderSize::Icon)
            .color(t.color("text-secondary"))
            .key(format!("{toggle_key}-spinner"))
            .build()
    });
    let agent_meta = agent_meta
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|meta| {
            text(format!("· {meta}"))
                .font(reasoning_model_font())
                .color(t.color("text-muted"))
                .truncate()
                .shrink()
                .min_w(0.0)
        });
    let label_el = (!label.is_empty()).then(|| {
        text(label)
            .font(header_type_font())
            .color(t.color("message-part-header-type"))
    });
    let meta_els = meta.into_iter().map(|item| {
        text(format!("· {item}"))
            .font(duration_font())
            .color(t.color("text-muted"))
    });
    let chevron = if disabled {
        rune::el().size(12.0, 12.0).a11y_hidden()
    } else {
        crate::disclosure::transcript_chevron(expanded)
    };
    crate::disclosure::DisclosureHeader::new(expanded)
        .key(toggle_key)
        .disabled(disabled)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .py(t.space(Space::Xs).px())
        .pr(t.space(Space::Sm).px())
        .hover(crate::disclosure::HoverFill::None)
        .chevron(chevron)
        .maybe_child(spinner)
        .maybe_child(label_el)
        .maybe_child(detail)
        .maybe_child(agent_meta)
        .children(meta_els)
        .row_pr(t.space(Space::Md).px())
        .row_hover(crate::disclosure::HoverFill::Overlay)
        .hover_actions(actions, reveal_actions)
        .on_toggle(press)
        .build()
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
        let toggle_side = if layout::touch_controls() {
            t.length(Length::TouchTarget).px()
        } else {
            20.0
        };
        header = header.child(
            crate::disclosure::button::<S>(&toggle_label, expanded, 12.0)
                .key(toggle_key)
                .size(toggle_side)
                .no_help()
                .custom_glyph(crate::disclosure::transcript_chevron(expanded))
                .on_press_tx(move |s, _| press(s))
                .build(),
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
