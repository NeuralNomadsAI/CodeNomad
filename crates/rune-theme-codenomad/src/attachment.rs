//! Shared composer and transcript attachment chip.
use crate::{
    Length, Space,
    layout::{self, Layout},
    tokens,
};
use rune::{El, Icon, icon, row, text};
pub use rune_kit::image_zoom::{CLOSE_KEY as PREVIEW_CLOSE_KEY, ImageZoom, StageZoom};

/// The height of a picture in a card, which leaves the cards around it in view.
pub const CARD_PICTURE_MAX_HEIGHT: f32 = 200.0;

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
    picture_with_enlarge::<()>(
        image,
        placeholder_size,
        label,
        mime,
        error,
        thumbnail,
        None,
        None::<(&str, String, fn(&mut ()))>,
    )
}

/// `max_height` lowers the picture's height bound, its ratio kept.
#[allow(clippy::too_many_arguments)]
pub fn picture_with_enlarge<S: 'static>(
    image: Option<&rune::Image>,
    placeholder_size: Option<[u32; 2]>,
    label: &str,
    mime: &str,
    error: Option<&str>,
    thumbnail: bool,
    max_height: Option<f32>,
    enlarge: Option<(&str, String, impl Fn(&mut S) + 'static)>,
) -> El {
    let max_edge = thumbnail.then(|| tokens(layout::dark()).length(Length::Icon).px());
    let preview = match (image, enlarge) {
        (Some(image), Some((enlarge_label, enlarge_key, press))) => {
            interactive_picture(image, label, max_edge, enlarge_label, enlarge_key, press)
        }
        (Some(image), None) => picture_pixels(image, label).map(|view| match max_edge {
            Some(edge) => view.max_w(edge).max_h(edge),
            None => view,
        }),
        (None, _) => None,
    }
    .or_else(|| {
        placeholder_size
            .and_then(|size| picture_placeholder(size, label))
            .map(|view| match max_edge {
                Some(edge) => view.max_w(edge).max_h(edge),
                None => view,
            })
    })
    .map(|view| match max_height {
        Some(height) => view.max_h(height),
        None => view,
    });
    rune::col()
        .full_width()
        .separate(Space::Xs)
        .children(preview)
        .children(error.map(crate::feedback::inline_error))
        .child(
            text(format!("{label} · {mime}"))
                .text_role(crate::TextRole::Label)
                .wrap(),
        )
}

fn interactive_picture<S: 'static>(
    image: &rune::Image,
    label: &str,
    max_edge: Option<f32>,
    enlarge_label: &str,
    enlarge_key: String,
    press: impl Fn(&mut S) + 'static,
) -> Option<El> {
    let [width, height] = image.size()?;
    if width == 0 || height == 0 {
        return None;
    }
    let max_w = max_edge.map_or(width as f32, |edge| (width as f32).min(edge));
    let max_h = max_edge.unwrap_or(512.0);
    let frame = row()
        .aspect_fit(width as f32 / height as f32)
        .max_w(max_w)
        .max_h(max_h);
    Some(
        enlarge_trigger(frame, enlarge_label, enlarge_key, press).child(
            rune::el()
                .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
                .w_full()
                .h_full()
                .role("img")
                .label(label),
        ),
    )
}

fn enlarge_trigger<S: 'static>(
    container: El,
    enlarge_label: &str,
    enlarge_key: String,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let action = std::rc::Rc::new(move |s: &mut S, _: &mut rune::Tx| press(s));
    let on_press = action.clone();
    container
        .key(enlarge_key)
        .role("button")
        .label(enlarge_label)
        .help(enlarge_label)
        .focusable(true)
        .cursor(rune::Cursor::Pointer)
        .focus_ring(1.0, 1.0, t.color("focus-ring-color"))
        .on_press(move |s: &mut S, tx: &mut rune::Tx| on_press(s, tx))
        .on_key(crate::primitives::enter_or_space_action(action))
}

fn picture_pixels(image: &rune::Image, label: &str) -> Option<El> {
    picture_pixels_with_max_h(image, label, 512.0)
}

fn picture_pixels_with_max_h(image: &rune::Image, label: &str, max_h: f32) -> Option<El> {
    let [width, height] = image.size()?;
    Some(
        rune::el()
            .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
            .aspect_fit(width as f32 / height as f32)
            .max_w(width as f32)
            .max_h(max_h)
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

pub fn avif_sequences_available() -> bool {
    rune::avif_sequences_available()
}

pub fn picture_hover(image: &rune::Image, label: &str, anchor: &str) -> Option<El> {
    let image = picture_pixels(image, label)?.max_w(320.0).max_h(320.0);
    let dark = layout::dark();
    let theme = tokens(dark);
    let body = crate::shell::popover::overlay_chrome(
        rune::col()
            .key("attachment-image-hover")
            .pad(Space::Sm)
            .child(image)
            .a11y_hidden()
            .inert(),
        dark,
        crate::shell::popover::PopoverBorder::None,
        false,
    );
    Some(crate::shell::popover::anchor_surface(
        body,
        anchor,
        rune_kit::Placement::TopStart,
        theme.popover_panel_gap(),
        None,
        crate::shell::popover::PopoverElevation::None,
        crate::shell::popover::PopoverTransition::FadeOut,
    ))
}

pub(crate) fn zoom_labels(locale: &str) -> [&'static str; 4] {
    [
        "window.menu.native.zoomOut",
        "filesPanel.image.fit",
        "window.menu.native.zoomIn",
        "window.menu.native.zoom",
    ]
    .map(|key| crate::catalogue::message(locale, key).expect("image control label"))
}

#[allow(clippy::too_many_arguments)]
pub fn picture_preview<S: 'static>(
    image: &rune::Image,
    label: &str,
    locale: &str,
    return_focus: &str,
    zoom: &ImageZoom,
    lens: impl for<'a> Fn(&'a mut S) -> &'a mut ImageZoom + 'static,
    reduced_motion: bool,
    close: impl Fn(&mut S, &mut rune::Tx) + 'static,
    on_key: impl Fn(&mut S, &rune::KeyEvent, &mut rune::Tx) -> bool + 'static,
) -> Option<El> {
    let natural = image.intrinsic_size()?;
    let [out, fit, into, _] = zoom_labels(locale);
    let close_label =
        crate::catalogue::message(locale, "sessionPreview.close").expect("close label");
    let pixels = rune::el()
        .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
        .role("img")
        .label(label);
    let k = crate::kit(layout::dark());
    let preview = rune_kit::image_zoom::Preview::new(lens, natural, pixels)
        .label(label)
        .labels(out, fit, into, close_label)
        .focus_return(return_focus)
        .on_close(close)
        .on_key(on_key)
        .build_auto(zoom, &k, reduced_motion);
    Some(
        rune::col()
            .key("attachment-preview")
            .absolute(0.0, 0.0)
            .full_width()
            .full_height()
            .fill(k.c.surface_raised)
            .child(preview),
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
    Some(
        enlarge_trigger(
            row().size(20.0, 20.0).center(),
            enlarge_label,
            enlarge_key,
            press,
        )
        .child(
            rune::el()
                .pixels_fit(image.pixels(), rune::SurfaceFit::Fit)
                .size(20.0, 20.0)
                .role("img")
                .label(label),
        ),
    )
}

/// Disabled opacity for the compact attachment download icon button (Solid visual parity).
const DOWNLOAD_DISABLED_OPACITY: f32 = 0.45;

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
        .disabled_opacity(DOWNLOAD_DISABLED_OPACITY)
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
    let size = tokens(layout::dark()).number("font-size-xs").px();
    let mut chip = crate::chip::Chip::new(name)
        .tone(crate::chip::ChipTone::Attachment)
        .pad_comfortable()
        .max_width(180.0)
        .auto_direction()
        .help(name);
    if let Some(el) = leading {
        chip = chip.leading(el);
    } else if let Some(glyph) = fallback_glyph {
        chip = chip.leading_icon(glyph, size);
    }
    if let Some(el) = action {
        chip = chip.trailing(el);
    }
    chip.build()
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
    let size = tokens(layout::dark()).number("font-size-xs").px();
    let mut chip = crate::chip::Chip::new(name)
        .tone(crate::chip::ChipTone::Attachment)
        .pad_comfortable()
        .wrap_anywhere()
        .auto_direction();
    if let Some(glyph) = glyph {
        chip = chip.leading_icon(glyph, size);
    }
    if let Some(el) = action {
        chip = chip.trailing(el);
    }
    chip.build()
}
