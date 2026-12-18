use crate::{
    Space, TextRole,
    layout::{self, Layout},
    tokens,
};
use rune::{El, ScrollSpec, Tx, col, el, row, text};
use std::rc::Rc;

/// Centered status card inside the viewport (ownership conflict, fallback, or occluded backdrop).
pub fn status_card(title: &str, detail: Option<&str>, actions: Vec<El>) -> El {
    let t = tokens(layout::dark());
    let mut card = crate::card::Card::inset()
        .max_width_px(480.0)
        .pad_style(crate::card::CardPadding::Comfortable)
        .separate(Space::Sm)
        .child(
            text(title)
                .role("status")
                .text_role(TextRole::Title)
                .color(t.color("text-primary"))
                .full_width()
                .min_w(0.0)
                .wrap(),
        );
    if let Some(detail) = detail.filter(|d| !d.is_empty()) {
        card = card.child(
            text(detail)
                .text_role(TextRole::MonoSmall)
                .color(t.color("text-secondary"))
                .literal_direction()
                .full_width()
                .min_w(0.0)
                .wrap(),
        );
    }
    if !actions.is_empty() {
        card = card.child(layout::action_row().children(actions));
    }
    col()
        .key("web-preview-status-scroll")
        .full_width()
        .full_height()
        .min_w(0.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            el().full_width()
                .min_w(0.0)
                .grow(1.0)
                .center()
                .pad(Space::Lg)
                .child(card.build()),
        )
        .hover_scrollbar()
}

/// Compact summary card showing the element targeted by a preview comment (tag/label + optional
/// truncated selector).
pub fn comment_target_summary(primary: &str, selector: Option<&str>) -> El {
    let t = tokens(layout::dark());
    let mut card = crate::card::Card::inset()
        .pad_style(crate::card::CardPadding::Compact)
        .separate(Space::Xxs)
        .child(
            text(primary)
                .key("preview-comment-target-primary")
                .text_role(TextRole::Small)
                .color(t.color("text-primary"))
                .literal_direction()
                .truncate()
                .full_width()
                .min_w(0.0),
        );
    if let Some(sel) = selector.filter(|s| !s.is_empty()) {
        card = card.child(
            text(sel)
                .key("preview-comment-target-selector")
                .text_role(TextRole::MonoSmall)
                .color(t.color("text-secondary"))
                .literal_direction()
                .truncate()
                .full_width()
                .min_w(0.0),
        );
    }
    card.build().key("preview-comment-target")
}

/// Modal dialog for adding a preview comment, restoring focus to `focus_return` on Escape,
/// close button, or backdrop dismissal.
pub fn comment_dialog<S: 'static>(
    key: &str,
    title: &str,
    close_label: &str,
    focus_return: &str,
    body: El,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let on_close = Rc::new(on_close);
    let close_press = Rc::clone(&on_close);
    let close = crate::window_control::close_button(
        crate::window_control::CloseKind::Window,
        close_label,
        move |s: &mut S, tx: &mut Tx| close_press(s, tx),
    )
    .key("close");
    let header = crate::window_frame::UtilityHeader::new(title)
        .key("header")
        .surface(crate::window_frame::HeaderSurface::Plain)
        .pad_uniform(Space::Md)
        .close_control(close)
        .build();
    let card = crate::window_frame::WindowFrame::new(title)
        .key(key)
        .max_width_px(480.0)
        .shrink_content()
        .min_height_px(0.0)
        .header(header)
        .child(body)
        .elevation(crate::window_frame::WindowElevation::Overlay)
        .build();
    crate::window_frame::CenteredDialog::dialog(key, card)
        .focus_return(focus_return)
        .on_close_tx(move |s: &mut S, tx: &mut Tx| on_close(s, tx))
        .build()
}

/// Compact SideCar status badge (rounded pill via `--chip-radius` per AGENTS.md).
pub fn sidecar_status_badge(label: &str, running: bool) -> El {
    let t = tokens(layout::dark());
    let ink = t.color(if running {
        "status-success"
    } else {
        "text-muted"
    });
    crate::chip::Chip::new(label)
        .tone(crate::chip::ChipTone::InsetBordered)
        .ink(ink)
        .padding(t.space(Space::Sm).px(), 2.0)
        .text_role(TextRole::Small)
        .live_status()
        .build()
}

/// Configured SideCar list row inside Settings -> SideCars.
pub fn sidecar_list_row(
    key: String,
    name: &str,
    endpoint: &str,
    base_detail: &str,
    status_label: &str,
    running: bool,
    actions: Vec<El>,
) -> El {
    let t = tokens(layout::dark());
    let info = col()
        .grow(1.0)
        .shrink()
        .min_w(160.0)
        .separate(Space::Xs)
        .child(
            text(name)
                .text_role(TextRole::Body)
                .color(t.color("text-primary"))
                .wrap_anywhere(),
        )
        .child(
            text(endpoint)
                .text_role(TextRole::MonoSmall)
                .color(t.color("text-secondary"))
                .literal_direction()
                .wrap_anywhere(),
        )
        .child(
            text(base_detail)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .literal_direction()
                .wrap_anywhere(),
        );
    let right = row()
        .center_y()
        .shrink()
        .min_w(0.0)
        .flex_wrap()
        .separate(Space::Xs)
        .child(sidecar_status_badge(status_label, running))
        .children(actions);
    row()
        .key(key)
        .full_width()
        .min_w(0.0)
        .py(t.space(Space::Sm).px())
        .flex_wrap()
        .center_y()
        .justify_between()
        .separate(Space::Sm)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(info)
        .child(right)
}

/// Compact inline SideCar caption line (e.g. derived `/sidecars/<id>` preview under Name field).
pub fn sidecar_caption(text_value: &str) -> El {
    let t = tokens(layout::dark());
    text(text_value)
        .text_role(TextRole::Small)
        .color(t.color("text-muted"))
        .literal_direction()
        .wrap()
}
