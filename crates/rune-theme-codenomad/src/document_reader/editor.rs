use super::*;
use crate::button::{Button, ButtonVariant, confirm_footer};
use rune::{TextEdit, Tx};
use rune_kit::code_editor::CodeEditor;
use std::sync::OnceLock;

mod anchor;
pub use anchor::{LineAnchor, SourceLayout};
mod folding;
pub use folding::{FoldGutter, fold_gutter, projected_source};

// The outer reader owns both scroll axes and the projected line-number gutter.
pub fn metrics(dark: bool) -> rune_kit::TextAreaMetrics {
    code_kit(dark)
        .metrics
        .text_area
        .expect("code_kit defines text_area metrics")
}
fn drawing_width(dark: bool, text: &str, viewport_width: f32) -> f32 {
    let m = metrics(dark);
    let lines = line_count(text);
    (source_width(dark, viewport_width)
        - gutter_width(m.style, lines)
        - tokens(dark).space(Space::Lg).px()
        + m.padding)
        .max(0.0)
}
pub fn field(
    dark: bool,
    path: &str,
    edit: &TextEdit,
    label: &str,
    wrap: bool,
    viewport_width: Option<f32>,
) -> CodeEditor {
    field_with_highlights(dark, path, edit, label, wrap, viewport_width, None)
}

pub fn field_with_highlights(
    dark: bool,
    path: &str,
    edit: &TextEdit,
    label: &str,
    wrap: bool,
    viewport_width: Option<f32>,
    highlights: Option<SearchHighlights<'_>>,
) -> CodeEditor {
    let m = metrics(dark);
    let viewport_width = viewport_width.map(|width| drawing_width(dark, &edit.text, width));
    let available = if wrap {
        viewport_width
    } else {
        let span = edit
            .text
            .split('\n')
            .map(|line| rune::text::advance(line, m.style))
            .fold(0.0, f32::max);
        Some((span.ceil() + 2.0 * m.padding + 1.0).max(viewport_width.unwrap_or_default()))
    };
    CodeEditor::new(edit)
        .label(label)
        .width(available)
        .rows(3)
        .padding(m.padding, m.padding)
        .line_numbers(false)
        .internal_scroll(false)
        .wrap_anywhere(wrap)
        .wrap_width(
            available
                .filter(|_| wrap)
                .map(|w| (w - 2.0 * m.padding).max(1.0)),
        )
        .highlight_active_line(false)
        .highlight_matching_brackets(false)
        .indent_with_tab(false)
        .auto_indent(false)
        .line_home_end(false)
        .spellcheck(false)
        .spans(source_spans(dark, path, &edit.text, highlights))
}

pub fn editor_view(
    dark: bool,
    field: El,
    text: &str,
    wrap: bool,
    viewport_width: Option<f32>,
    anchor_watch: El,
) -> El {
    // The gutter's wrap width excludes the editor's inner padding; its logical lines
    // use the same line spacing as the editor.
    let width = if wrap {
        viewport_width.map(|width| source_width(dark, width))
    } else {
        None
    };
    let m = metrics(dark);
    let gutter = gutter_style(dark, text, width, m.style, m.padding).pt(m.padding);
    source_frame(dark, field, gutter, wrap, anchor_watch)
}

pub fn source_frame(dark: bool, body: El, gutter: El, wrap: bool, anchor_watch: El) -> El {
    source_view(
        dark,
        rune::row()
            .w_full()
            .literal_direction()
            .child(gutter)
            .child(body)
            .child(anchor_watch.pin(Some(0.0), Some(0.0), None, None)),
        wrap,
    )
}

#[inline(never)]
pub(crate) fn build_code_kit(
    dark: bool,
    base: &rune_kit::Kit,
    inset_bg: rune::Color,
) -> Box<rune_kit::Kit> {
    let mut kit = Box::new(base.clone());
    let style = source_font(dark);
    kit.ty.ui = style;
    kit.ty.mono = style;
    kit.c.bg_base = inset_bg;
    kit.c.layer_01 = inset_bg;
    kit.c.border_muted = rune::Color::TRANSPARENT;
    kit.metrics.text_area = Some(rune_kit::TextAreaMetrics {
        style,
        padding: tokens(dark).space(Space::Sm).px(),
    });
    kit
}

pub fn code_kit(dark: bool) -> crate::KitRef {
    if let Some(palette) = crate::palettes::active(dark) {
        return match palette {
            crate::palettes::ResolvedPalette::BuiltIn(palette) => {
                crate::KitRef::static_kit(palette.code.get_or_init(|| {
                    build_code_kit(dark, &kit(dark), tokens(dark).color("surface-inset"))
                }))
            }
            crate::palettes::ResolvedPalette::Custom(palette) => {
                crate::KitRef::dynamic(palette, crate::kit::DynamicKit::Code)
            }
        };
    }
    static KITS: [OnceLock<Box<rune_kit::Kit>>; 4] = [const { OnceLock::new() }; 4];
    crate::KitRef::static_kit(
        KITS[crate::palette_index(dark)]
            .get_or_init(|| build_code_kit(dark, &kit(dark), tokens(dark).color("surface-inset"))),
    )
}

const SAVE: rune::Icon = rune::Icon {
    name: "lucide-save",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z"/><path d="M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7M7 3v4a1 1 0 0 0 1 1h7"/></g>"#,
};

pub fn save<S: 'static>(
    dark: bool,
    label: &str,
    shortcut: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark);
    let side = t
        .length(if crate::layout::touch_controls() {
            Length::TouchTarget
        } else {
            Length::ControlSmall
        })
        .px();
    let border = t.metric("gitContext", "borderBottomWidth").px();
    let help = if shortcut.is_empty() {
        label.to_owned()
    } else {
        format!("{label} ({shortcut})")
    };
    crate::icon_button::IconButton::action(&SAVE, label)
        .help(help)
        .size(side)
        .icon_size(t.length(Length::Icon).px())
        .surface(crate::icon_button::IconButtonSurface::Bordered {
            fill_role: "surface-canvas",
            border_width: border,
        })
        .disabled(disabled)
        .disabled_opacity(0.55)
        .activate_on_space(false)
        .on_press_tx(press)
        .build_for(dark)
}

pub fn confirmation<S: 'static>(
    dark: bool,
    message: &str,
    cancel: &str,
    confirm: &str,
    decide: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    confirmation_with_variant(
        dark,
        message,
        Vec::new(),
        cancel,
        confirm,
        ButtonVariant::Primary,
        decide,
    )
}

/// Destructive [`confirmation`] whose confirm action uses the shared Danger button variant.
pub fn confirmation_danger<S: 'static>(
    dark: bool,
    message: &str,
    cancel: &str,
    confirm: &str,
    decide: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    confirmation_with_variant(
        dark,
        message,
        Vec::new(),
        cancel,
        confirm,
        ButtonVariant::Danger,
        decide,
    )
}

/// [`confirmation`] with `extra` rows (an error line, an option) between the message and the
/// buttons.
pub fn confirmation_with<S: 'static>(
    dark: bool,
    message: &str,
    extra: Vec<El>,
    cancel: &str,
    confirm: &str,
    decide: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    confirmation_with_variant(
        dark,
        message,
        extra,
        cancel,
        confirm,
        ButtonVariant::Primary,
        decide,
    )
}

/// Destructive [`confirmation_with`] whose confirm action uses the shared Danger button variant.
pub fn confirmation_with_danger<S: 'static>(
    dark: bool,
    message: &str,
    extra: Vec<El>,
    cancel: &str,
    confirm: &str,
    decide: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    confirmation_with_variant(
        dark,
        message,
        extra,
        cancel,
        confirm,
        ButtonVariant::Danger,
        decide,
    )
}

fn confirmation_with_variant<S: 'static>(
    dark: bool,
    message: &str,
    extra: Vec<El>,
    cancel: &str,
    confirm: &str,
    confirm_variant: ButtonVariant,
    decide: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    let t = tokens(dark);
    let decide = std::rc::Rc::new(decide);
    let cancel = Button::secondary(cancel)
        .key("file-decision-cancel")
        .autofocus(true)
        .on_press_tx({
            let decide = decide.clone();
            move |s, tx| decide(s, false, tx)
        })
        .build_for(dark);
    let confirm = Button::new(confirm, confirm_variant)
        .key("file-decision-confirm")
        .on_press_tx({
            let decide = decide.clone();
            move |s, tx| decide(s, true, tx)
        })
        .build_for(dark);
    let enter = decide.clone();
    let card = crate::window_frame::WindowFrame::new(message)
        .alert()
        .max_width_px(t.length(Length::TouchTarget).px() * 10.0)
        .frame_border(crate::card::CardBorder::None)
        .pad_style(crate::card::CardPadding::Comfortable)
        .separate(Space::Md)
        .child(rune::text(message).wrap())
        .children(extra)
        .child(confirm_footer(cancel, confirm))
        .build_surface_for(dark)
        .on_key(move |s: &mut S, key, tx| {
            if key.key != rune::Key::Enter || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                enter(s, tx.focused() == Some("file-decision-confirm"), tx);
            }
            true
        })
        .modal_tx(true, move |s, tx| decide(s, false, tx));
    crate::window_frame::centered_backdrop_for("file-decision-backdrop", card, dark)
}

#[cfg(test)]
mod code_kit_tests {
    use super::*;
    use crate::palettes::{
        ColorField, built_in, custom, increased_contrast, with_palette, with_resolved,
    };

    #[test]
    fn code_kit_tracks_active_built_in_contrast_and_custom_palettes() {
        let dark_palettes: Vec<_> = built_in().iter().filter(|p| p.dark).collect();
        let first = dark_palettes[0];
        let second = dark_palettes
            .iter()
            .copied()
            .find(|p| p.id != first.id)
            .expect("multiple dark built-in palettes");
        let contrast = increased_contrast(Some(first), true).expect("high-contrast variant");

        let (first_bg, first_fg) = with_palette(Some(first), || {
            let k = code_kit(true);
            assert!(k.metrics.text_area.is_some());
            assert_eq!(k.ty.mono, source_font(true));
            assert_eq!(k.c.layer_01, k.c.bg_base);
            assert_eq!(k.c.border_muted, rune::Color::TRANSPARENT);
            (k.c.bg_base, k.c.text_base)
        });
        let (second_bg, second_fg) = with_palette(Some(second), || {
            let k = code_kit(true);
            (k.c.bg_base, k.c.text_base)
        });
        let (contrast_bg, contrast_fg) = with_palette(Some(contrast), || {
            let k = code_kit(true);
            (k.c.bg_base, k.c.text_base)
        });
        assert!(
            first_bg != second_bg || first_fg != second_fg,
            "switching built-in dark palettes must update code_kit colors"
        );
        assert!(
            first_bg != contrast_bg || first_fg != contrast_fg,
            "high contrast must update code_kit colors"
        );

        let base_colors = first.colors();
        let edited_colors = base_colors
            .with(ColorField::SurfaceBase, "#102820")
            .and_then(|c| c.with(ColorField::TextPrimary, "#F5E6C8"))
            .expect("valid custom colors");
        let custom_a = custom(Some("custom-a"), true, false, base_colors);
        let custom_b = custom(Some("custom-a"), true, false, edited_colors);
        let (a_bg, a_fg) = with_resolved(Some(custom_a), || {
            let k = code_kit(true);
            assert!(k.metrics.text_area.is_some());
            (k.c.bg_base, k.c.text_base)
        });
        let (b_bg, b_fg) = with_resolved(Some(custom_b), || {
            let k = code_kit(true);
            (k.c.bg_base, k.c.text_base)
        });
        assert_ne!(a_bg, b_bg, "custom palette background must update code_kit");
        assert_ne!(a_fg, b_fg, "custom palette foreground must update code_kit");
    }
}
