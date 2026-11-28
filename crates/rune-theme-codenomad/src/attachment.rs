//! Shared composer and transcript attachment chip.
use crate::{
    Length, Space,
    layout::{self, Layout},
    tokens,
};
use rune::{El, Icon, TextStyle, icon, row, text};

pub fn picture(
    image: Option<&rune::Image>,
    label: &str,
    mime: &str,
    error: Option<&str>,
    thumbnail: bool,
) -> El {
    picture_with_placeholder(image, None, label, mime, error, thumbnail)
}

pub fn picture_with_placeholder(
    image: Option<&rune::Image>,
    placeholder_size: Option<[u32; 2]>,
    label: &str,
    mime: &str,
    error: Option<&str>,
    thumbnail: bool,
) -> El {
    let preview = image
        .and_then(|image| picture_pixels(image, label))
        .or_else(|| placeholder_size.and_then(|size| picture_placeholder(size, label)))
        .map(|view| {
            if thumbnail {
                let edge = tokens(layout::dark()).length(Length::Icon).px();
                view.max_w(edge).max_h(edge)
            } else {
                view
            }
        });
    rune::col()
        .full_width()
        .separate(Space::Xs)
        .children(preview)
        .children(error.map(|error| text(error).wrap().role("status")))
        .child(
            text(format!("{label} · {mime}"))
                .text_role(crate::TextRole::Label)
                .wrap(),
        )
}

fn picture_pixels(image: &rune::Image, label: &str) -> Option<El> {
    let [width, height] = image.size()?;
    Some(
        rune::el()
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
            .aspect_fit(width as f32 / height as f32)
            .max_w(width as f32)
            .max_h(512.0)
            .role("img")
            .label(label),
    )
}

fn picture_placeholder([width, height]: [u32; 2], label: &str) -> Option<El> {
    if width == 0 || height == 0 {
        return None;
    }
    Some(
        rune::el()
            .aspect_fit(width as f32 / height as f32)
            .max_w(width as f32)
            .max_h(512.0)
            .role("img")
            .label(label),
    )
}

pub fn decoded_size(image: &rune::Image) -> Option<[u32; 2]> {
    image.size()
}

pub fn picture_hover(image: &rune::Image, label: &str, anchor: &str) -> Option<El> {
    let image = picture_pixels(image, label)?.max_w(320.0).max_h(320.0);
    let dark = layout::dark();
    let theme = tokens(dark);
    let body = rune::col()
        .key("attachment-image-hover")
        .pad(Space::Sm)
        .fill(theme.color("surface-overlay"))
        .child(image)
        .a11y_hidden()
        .inert();
    Some(rune_kit::popover::anchored(
        &crate::kit(dark),
        body,
        anchor,
        rune_kit::Placement::TopStart,
        theme.space(Space::Sm).px(),
    ))
}

pub fn picture_preview<S: 'static>(
    image: &rune::Image,
    label: &str,
    close_label: &str,
    return_focus: &str,
    close: impl Fn(&mut S) + Clone + 'static,
) -> Option<El> {
    let preview = picture_pixels(image, label)?;
    let theme = tokens(layout::dark());
    Some(
        rune::col()
            .key("attachment-preview")
            .absolute(0.0, 0.0)
            .full_width()
            .full_height()
            .center()
            .pad(Space::Md)
            .fill(theme.color("surface-overlay"))
            .role("dialog")
            .label(label)
            .child(
                layout::action_row()
                    .child(text(label).text_role(crate::TextRole::Title))
                    .child(
                        layout::button(close_label, false, close.clone())
                            .key("close-attachment-preview")
                            .autofocus(),
                    ),
            )
            .child(preview)
            .focus_return(return_focus)
            .modal(true, close),
    )
}

pub fn chip(name: &str, glyph: Option<&'static Icon>, action: Option<El>) -> El {
    let t = tokens(layout::dark());
    let ink = t.color("attachment-chip-text");
    let size = t.number("font-size-xs").px();
    row()
        .center_y()
        .shrink()
        .min_w(0.0)
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(t.color("attachment-chip-bg"))
        .border(1.0, t.color("attachment-chip-ring"))
        .children(glyph.map(|glyph| icon(glyph, size).color(ink).a11y_hidden()))
        .child(
            text(name)
                .shrink()
                .min_w(0.0)
                .dir(rune::Direction::Auto)
                .wrap_anywhere()
                .font(TextStyle::new(size, t.number("font-weight-medium").px()))
                .color(ink),
        )
        .children(action)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStatusTone {
    Working,
    Permission,
    Retrying,
    Compacting,
    Idle,
    Neutral,
}

const SESSION_STATUS_FONT_SIZE: f32 = 10.4;
const SESSION_STATUS_MIN_HEIGHT: f32 = 22.0;
const SESSION_STATUS_DOT_SIZE: f32 = 8.0;
const SESSION_STATUS_DOT_RADIUS: f32 = 4.0;
const SESSION_STATUS_BORDER_ALPHA: f32 = 0.28;

pub fn session_status_badge(tone: SessionStatusTone, label: &str) -> El {
    let t = tokens(layout::dark());
    let (fg_token, bg_token) = match tone {
        SessionStatusTone::Working => ("session-status-working-fg", "session-status-working-bg"),
        SessionStatusTone::Permission => (
            "session-status-permission-fg",
            "session-status-permission-bg",
        ),
        SessionStatusTone::Retrying => ("status-error", "status-error-bg"),
        SessionStatusTone::Compacting => (
            "session-status-compacting-fg",
            "session-status-compacting-bg",
        ),
        SessionStatusTone::Idle => ("session-status-idle-fg", "session-status-idle-bg"),
        SessionStatusTone::Neutral => ("badge-neutral-text", "badge-neutral-bg"),
    };
    let fg = t.color(fg_token);
    let bg = t.color(bg_token);
    let dot = rune::el()
        .size(SESSION_STATUS_DOT_SIZE, SESSION_STATUS_DOT_SIZE)
        .radius(SESSION_STATUS_DOT_RADIUS)
        .fill(fg)
        .a11y_hidden();
    row()
        .center_y()
        .shrink()
        .min_w(0.0)
        .min_h(SESSION_STATUS_MIN_HEIGHT)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .gap(t.space(Space::Xs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(bg)
        .border(1.0, fg.alpha(SESSION_STATUS_BORDER_ALPHA))
        .role("status")
        .label(label)
        .child(dot)
        .child(
            text(label.to_uppercase())
                .font(
                    TextStyle::new(
                        SESSION_STATUS_FONT_SIZE,
                        t.number("font-weight-medium").px(),
                    )
                    .lh(SESSION_STATUS_FONT_SIZE)
                    .tracking(SESSION_STATUS_FONT_SIZE * 0.05),
                )
                .color(fg)
                .a11y_hidden(),
        )
}

pub fn status_badge(label: &str) -> El {
    let t = tokens(layout::dark());
    let size = t.number("font-size-xs").px();
    row()
        .center_y()
        .shrink()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(t.color("badge-neutral-bg"))
        .role("status")
        .child(
            text(label)
                .font(TextStyle::new(size, t.number("font-weight-medium").px()))
                .color(t.color("badge-neutral-text")),
        )
}
