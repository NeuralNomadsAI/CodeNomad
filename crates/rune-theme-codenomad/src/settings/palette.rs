//! Palette swatch strip, responsive workbench layout, and interactive color editor chrome.
//!
//! `rune-kit` (`50ee34cb1`) `ColorPicker` is not adopted here:
//! - `rune-kit-core/src/controls/color_picker/mod.rs:254-363` forces a 2D HSV plane + hue strip +
//!   mode-switching Hex/RGB spinbuttons instead of CodeNomad's Hex + simultaneous sRGB sliders
//!   (which already compose `rune_kit::TextInput` and `rune_kit::Slider`);
//! - `color_picker/mod.rs:283, 286, 307` hardcodes round thumb/strip radii and a drop shadow,
//!   violating CodeNomad's square-corner rule;
//! - `color_picker/mod.rs:41-43` notes 1/4095 HSV drag-cancel quantization drift vs exact 8-bit
//!   sRGB, and `color_picker/mod.rs:188-190, 443, 473` overwrites partial hex on blur under key
//!   `"hex"`.
use crate::{
    Space, TextRole,
    card::{CardBorder, CardPadding},
    layout::{self, Layout},
    palettes::{normalize_hex, parse_rgb},
    tokens,
    window_control::CloseKind,
    window_frame::{CenteredDialog, HeaderSurface, UtilityHeader, WindowFrame},
};
use rune::{Color, El, TextEdit, col, el, row, text};
use rune_kit::Slider;

const PICKER_WIDTH: f32 = 160.0;
const SWATCH_COUNT: f32 = 13.0;
const SWATCH_TARGET_DESKTOP: f32 = 24.0;
const SWATCH_TARGET_TOUCH: f32 = 40.0;
const SWATCH_INNER: f32 = 18.0;
const SWATCH_GAP: f32 = 2.0;
const SWATCH_PAD: f32 = 6.0;
const EDITOR_WIDTH: f32 = 280.0;
const SLIDER_WIDTH: f32 = 176.0;
const PREVIEW_SIZE: f32 = 20.0;

pub struct SwatchItem<'a> {
    pub key: &'static str,
    pub hex: &'a str,
    pub label: &'a str,
    pub accessible_label: String,
    pub selected: bool,
    pub disabled: bool,
}

/// Computes whether the 13-swatch strip still fits beside the picker and trailing actions,
/// matching `palette-strip-fit.ts` rather than a fixed breakpoint.
pub fn workbench_stacked(workbench_width: f32, actions_width: f32, coarse: bool) -> bool {
    if workbench_width <= 0.0 {
        return false;
    }
    let gap = tokens(layout::dark()).space(Space::Sm).px();
    let target = if coarse {
        SWATCH_TARGET_TOUCH
    } else {
        SWATCH_TARGET_DESKTOP
    };
    let strip = SWATCH_COUNT * target + (SWATCH_COUNT - 1.0) * SWATCH_GAP + SWATCH_PAD;
    PICKER_WIDTH + strip + actions_width + 2.0 * gap > workbench_width
}

pub fn workbench(picker: El, swatches: Option<El>, actions: El, stacked: bool) -> El {
    let actions = actions.key("palette-actions");
    let content = if stacked {
        col()
            .full_width()
            .separate(Space::Sm)
            .child(
                row()
                    .full_width()
                    .center_y()
                    .separate(Space::Sm)
                    .child(el().min_w(PICKER_WIDTH).grow(1.0).shrink().child(picker))
                    .child(actions),
            )
            .children(swatches)
    } else {
        row()
            .full_width()
            .center_y()
            .separate(Space::Sm)
            .child(el().w(PICKER_WIDTH).child(picker))
            .children(swatches.map(|strip| el().grow(1.0).shrink().child(strip)))
            .child(actions)
    };
    el().key("palette-workbench").full_width().child(content)
}

pub fn action_bar(buttons: impl IntoIterator<Item = El>, stacked: bool) -> El {
    let bar = row()
        .center_y()
        .justify_end()
        .separate(Space::Xs)
        .children(buttons);
    if stacked { bar.flex_wrap() } else { bar }
}

pub fn swatch_strip<S: 'static>(
    items: &[SwatchItem<'_>],
    stacked: bool,
    coarse: bool,
    on_pick: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let target = if coarse {
        SWATCH_TARGET_TOUCH
    } else {
        SWATCH_TARGET_DESKTOP
    };
    let border_rest = t.color("border-base");
    let border_selected = t.color("accent-primary");
    let mut strip = row()
        .key("palette-swatches")
        .center_y()
        .gap(SWATCH_GAP)
        .padding(3.0);
    if stacked {
        strip = strip.full_width().flex_wrap();
    }
    for (index, item) in items.iter().enumerate() {
        let [r, g, b] = parse_rgb(item.hex).unwrap_or([0, 0, 0]);
        let fill = Color::srgb_u8(r, g, b);
        let swatch = el().w(SWATCH_INNER).h(SWATCH_INNER).fill(fill).border(
            if item.selected { 2.0 } else { 1.0 },
            if item.selected {
                border_selected
            } else {
                border_rest
            },
        );
        let mut cell = el()
            .key(format!("palette-swatch-{}", item.key))
            .w(target)
            .h(target)
            .center()
            .role("button")
            .label(item.accessible_label.clone())
            .checked(item.selected)
            .help(item.label)
            .disabled(item.disabled)
            .child(swatch);
        if !item.disabled {
            let press = on_pick.clone();
            let key_press = on_pick.clone();
            cell = cell
                .focusable(true)
                .cursor(rune::Cursor::Pointer)
                .hover(t.color("surface-hover-overlay"))
                .focus_ring(
                    t.metric("windowIconFocus", "outlineWidth").px(),
                    -1.0,
                    t.color("focus-ring-color"),
                )
                .on_press(move |s: &mut S| press(s, index))
                .on_key(move |s: &mut S, event, tx| {
                    if event.mods != rune::Mods::default() || tx.key_repeat() {
                        return false;
                    }
                    if event.key == rune::Key::Enter
                        || matches!(&event.key, rune::Key::Text(txt) if txt == " ")
                    {
                        key_press(s, index);
                        return true;
                    }
                    false
                });
        }
        strip = strip.child(cell);
    }
    strip
}

#[allow(clippy::too_many_arguments)]
pub fn color_editor<S: 'static>(
    title: &str,
    hex: &str,
    rgb: [u8; 3],
    hex_input: &TextEdit,
    close_label: &str,
    on_hex_edit: impl Fn(&mut S) -> &mut TextEdit + 'static,
    on_hex_change: impl Fn(&mut S) + 'static,
    on_channel: impl Fn(&mut S, usize, u8) + Clone + 'static,
    on_close: impl Fn(&mut S) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = crate::kit(dark);
    let field_kit = crate::field_kit(dark);
    let width = crate::window_frame::clamped_modal_width(
        crate::theme_context::window_size().0,
        EDITOR_WIDTH,
        1100.0,
    );
    let slider_width =
        (width - 2.0 * t.space(Space::Md).px() - 16.0 - 28.0 - 2.0 * t.space(Space::Xs).px() - 2.0)
            .clamp(80.0, SLIDER_WIDTH);
    let preview = el()
        .w(PREVIEW_SIZE)
        .h(PREVIEW_SIZE)
        .fill(Color::srgb_u8(rgb[0], rgb[1], rgb[2]))
        .border(1.0, t.color("border-base"))
        .a11y_hidden();
    let close_modal = on_close.clone();
    let close_btn = on_close;
    let hex_invalid = normalize_hex(&hex_input.text).is_none();
    let hex_field = layout::hinted_literal_field(hex_input, "#RRGGBB")
        .label(title)
        .autofill(rune::Autofill::Off)
        .invalid(hex_invalid)
        .on_edit(on_hex_edit)
        .on_change(move |s: &mut S, _| on_hex_change(s))
        .build(&field_kit)
        .key("palette-color-hex");
    let channels = [("R", 0usize), ("G", 1usize), ("B", 2usize)].map(|(name, idx)| {
        let on_channel = on_channel.clone();
        let value = rgb[idx];
        row()
            .full_width()
            .center_y()
            .separate(Space::Xs)
            .child(text(name).text_role(TextRole::Mono).w(16.0).a11y_hidden())
            .child(
                Slider::new(format!("palette-channel-{name}"), f32::from(value))
                    .range(0.0..=255.0)
                    .step(1.0)
                    .width(slider_width)
                    .label(format!("{title} {name}"))
                    .hide_label()
                    .value_text(value.to_string())
                    .on_change(move |s: &mut S, next, _| {
                        on_channel(s, idx, next.round().clamp(0.0, 255.0) as u8);
                    })
                    .build(&kit),
            )
            .child(
                text(format!("{value:3}"))
                    .text_role(TextRole::Mono)
                    .w(28.0)
                    .a11y_hidden(),
            )
    });
    let header = UtilityHeader::new(title)
        .surface(HeaderSurface::Plain)
        .no_pad()
        .separate(Space::Xs)
        .title_role(TextRole::Button)
        .heading_role(false)
        .leading(preview)
        .action(text(hex).text_role(TextRole::Mono))
        .close_button(CloseKind::Window, close_label, None, move |s, _| {
            close_btn(s)
        })
        .build_for(dark);
    let dialog = WindowFrame::new(title)
        .key("palette-color-editor")
        .width_px(width)
        .frame_border(CardBorder::Strong)
        .pad_style(CardPadding::Regular)
        .separate(Space::Sm)
        .header(header)
        .child(hex_field)
        .children(channels)
        .elevation(crate::window_frame::WindowElevation::Overlay)
        .build_for(dark);
    CenteredDialog::dialog("palette-color-editor", dialog)
        .backdrop_key("palette-color-editor-layer")
        .click_outside(true)
        .on_close_tx(move |s, _| close_modal(s))
        .build_for(dark)
}

pub fn name_editor<S: 'static>(
    label: &str,
    edit: &TextEdit,
    disabled: bool,
    on_edit: impl Fn(&mut S) -> &mut TextEdit + 'static,
    on_change: impl Fn(&mut S) + 'static,
) -> El {
    let field_kit = crate::field_kit(layout::dark());
    row()
        .key("palette-name-editor")
        .full_width()
        .center_y()
        .separate(Space::Sm)
        .child(text(label).text_role(TextRole::Label))
        .child(
            el().grow(1.0).shrink().child(
                layout::field(edit)
                    .label(label)
                    .autofill(rune::Autofill::Off)
                    .disabled(disabled)
                    .on_edit(on_edit)
                    .on_change(move |s: &mut S, _| on_change(s))
                    .build(&field_kit)
                    .key("palette-name-input"),
            ),
        )
}

pub fn confirm_dialog<S: 'static>(
    message: &str,
    confirm_label: &str,
    cancel_label: &str,
    decide: impl Fn(&mut S, bool, &mut rune::Tx) + Clone + 'static,
) -> El {
    crate::document_reader::editor::confirmation_danger(
        layout::dark(),
        message,
        cancel_label,
        confirm_label,
        decide,
    )
}
