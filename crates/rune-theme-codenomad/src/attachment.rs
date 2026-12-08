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
        theme.popover_panel_gap(),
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
            .pad(Space::Md)
            .fill(theme.color("surface-overlay"))
            .role("dialog")
            .label(label)
            .child(
                // Same top-right × as the other transcript-covering previews.
                row()
                    .full_width()
                    .center_y()
                    .child(text(label).text_role(crate::TextRole::Title).truncate())
                    .child(rune::el().grow(1.0))
                    .child(
                        crate::window_control::close_button(
                            crate::window_control::CloseKind::Window,
                            close_label,
                            {
                                let close = close.clone();
                                move |s: &mut S, _| close(s)
                            },
                        )
                        .key("close-attachment-preview")
                        .autofocus(),
                    ),
            )
            // The header stays at the top; only the image centers in the space below.
            .child(rune::col().full_width().remaining().center().child(preview))
            .focus_return(return_focus)
            .modal(true, close),
    )
}

/// Lucide Download icon matching Solid `.attachment-download` inside `.attachment-chip`.
pub static DOWNLOAD: Icon = Icon {
    name: "lucide-download",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 16v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/><path d="m8 12 4 4 4-4"/><path d="M12 4v12"/></g>"#,
};

/// Horizontal wrapped attachments row matching Solid `.message-attachments`.
pub fn attachments_row() -> El {
    let t = tokens(layout::dark());
    row()
        .w_full()
        .min_w(0.0)
        .flex_wrap()
        .center_y()
        .gap(6.0)
        .pt(t.space(Space::Sm).px())
        .mt(t.space(Space::Xs).px())
        .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
        .border_layout()
}

/// Compact 20×20 image thumbnail inside a user attachment chip, clickable to enlarge.
pub fn chip_thumbnail<S: 'static>(
    image: &rune::Image,
    label: &str,
    enlarge_label: &str,
    enlarge_key: String,
    press: impl Fn(&mut S) + 'static,
) -> Option<El> {
    let [width, height] = image.size()?;
    if width == 0 || height == 0 {
        return None;
    }
    let t = tokens(layout::dark());
    let action = std::rc::Rc::new(move |s: &mut S, _: &mut rune::Tx| press(s));
    let on_press = action.clone();
    Some(
        row()
            .key(enlarge_key)
            .size(20.0, 20.0)
            .center()
            .role("button")
            .label(enlarge_label)
            .help(enlarge_label)
            .focusable(true)
            .cursor(rune::Cursor::Pointer)
            .focus_ring(1.0, 1.0, t.color("focus-ring-color"))
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(layout::enter_action(action))
            .child(
                rune::el()
                    .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
                    .size(20.0, 20.0)
                    .role("img")
                    .label(label),
            ),
    )
}

/// Compact square icon-only download button inside `.attachment-chip` matching Solid `.attachment-download`.
pub fn download_icon_button<S: 'static>(
    key: String,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    crate::icon_button::IconButton::action(&DOWNLOAD, label)
        .key(key)
        .size(16.0)
        .icon_size(12.0)
        .disabled(disabled)
        .disabled_opacity(0.45)
        .activate_on_space(false)
        .on_press_tx(move |s, _| press(s))
        .build()
        .ml(2.0)
}

/// Compact pill attachment chip for message files matching Solid `message-item.tsx` `.attachment-chip`:
/// truncated at 180 px with full filename tooltip, optional leading thumbnail or fallback icon.
pub fn file_chip_with_leading(
    name: &str,
    leading: Option<El>,
    fallback_glyph: Option<&'static Icon>,
    action: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let ink = t.color("attachment-chip-text");
    let size = t.number("font-size-xs").px();
    let leading =
        leading.or_else(|| fallback_glyph.map(|glyph| icon(glyph, size).color(ink).a11y_hidden()));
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
        .help(name)
        .children(leading)
        .child(
            text(name)
                .shrink()
                .min_w(0.0)
                .max_w(180.0)
                .truncate()
                .dir(rune::Direction::Auto)
                .font(TextStyle::new(size, t.number("font-weight-medium").px()))
                .color(ink),
        )
        .children(action)
}

/// Compact pill attachment chip for non-image message files (truncated at 180 px with tooltip).
pub fn file_chip(name: &str, glyph: Option<&'static Icon>, action: Option<El>) -> El {
    file_chip_with_leading(name, None, glyph, action)
}

/// Non-image tool file output row displaying file icon, filename and MIME caption.
pub fn tool_file(name: &str, mime: &str, action: Option<El>) -> El {
    let t = tokens(layout::dark());
    let size = t.number("font-size-xs").px();
    row()
        .full_width()
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(
            icon(&crate::workspace_tree::icons::FILE, size)
                .color(t.color("text-secondary"))
                .a11y_hidden(),
        )
        .child(
            text(format!("{name} · {mime}"))
                .text_role(crate::TextRole::Label)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .wrap_anywhere(),
        )
        .children(action)
}

/// General attachment / skill / composer chip keeping full wrapped text (no 180 px truncation).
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
