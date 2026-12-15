use super::*;
use crate::button::{Button, ButtonVariant, confirm_footer};
use rune::{TextEdit, Tx};
use rune_kit::TextArea;
pub use rune_kit::code_editor::{FoldByteMap, FoldMap, FoldRange};
use std::sync::OnceLock;

mod anchor;
pub use anchor::{LineAnchor, SourceLayout};
mod folding;
pub use folding::FoldGutter;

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

pub fn source_layout(text: &str, wrap: bool, width: Option<f32>) -> SourceLayout {
    SourceLayout::new(crate::layout::dark(), text, wrap, width)
}

pub fn fold_gutter<S: 'static>(
    displayed: &str,
    layout: SourceLayout,
    folds: FoldGutter<'_>,
    label: impl Fn(usize, bool) -> String,
    press: impl Fn(&mut S, usize, &mut Tx) + 'static,
) -> El {
    folding::fold_gutter(
        crate::layout::dark(),
        displayed,
        layout,
        folds,
        label,
        press,
    )
}

pub fn projected_source(
    path: &str,
    text: &str,
    wrap: bool,
    highlights: Option<SearchHighlights<'_>>,
) -> El {
    folding::projected_source(crate::layout::dark(), path, text, wrap, highlights)
}

fn field_with_highlights(
    dark: bool,
    path: &str,
    edit: &TextEdit,
    label: &str,
    wrap: bool,
    viewport_width: Option<f32>,
    highlights: Option<SearchHighlights<'_>>,
) -> TextArea {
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
    // Keep Kit's TextArea until CodeEditor can opt out of built-in code key
    // interception (unconditional Key::Enter and per-key full-buffer hashing)
    // and share the reader's external viewport and projected-fold keys.
    TextArea::new(edit)
        .label(label)
        .width(available)
        .spellcheck(false)
        .wrap_anywhere()
        .spans(source_spans(dark, path, &edit.text, highlights))
}

#[allow(clippy::too_many_arguments)]
pub fn source_editor<S: 'static>(
    path: &str,
    edit: &TextEdit,
    label: &str,
    wrap: bool,
    viewport_width: Option<f32>,
    highlights: Option<SearchHighlights<'_>>,
    on_edit: impl for<'a> Fn(&'a mut S) -> &'a mut TextEdit + 'static,
    on_change: impl Fn(&mut S, &mut Tx) + 'static,
    on_submit: impl Fn(&mut S, &mut Tx) + 'static,
    on_key: impl Fn(&mut S, &rune::KeyEvent, &mut Tx) -> bool + 'static,
) -> El {
    let dark = crate::layout::dark();
    field_with_highlights(dark, path, edit, label, wrap, viewport_width, highlights)
        .on_edit(on_edit)
        .on_change(on_change)
        .on_submit(on_submit)
        .on_key(on_key)
        .build(&code_kit(dark))
}

pub fn editor_view(
    field: El,
    text: &str,
    wrap: bool,
    viewport_width: Option<f32>,
    anchor_watch: El,
) -> El {
    let dark = crate::layout::dark();
    // The gutter's wrap width excludes the editor's inner padding; its logical lines
    // use the same line spacing as the editor.
    let width = if wrap {
        viewport_width.map(|width| source_width(dark, width))
    } else {
        None
    };
    let m = metrics(dark);
    let gutter = gutter_style(dark, text, width, m.style, m.padding).pt(m.padding);
    source_frame_for(dark, field, gutter, wrap, anchor_watch)
}

pub fn source_frame(body: El, gutter: El, wrap: bool, anchor_watch: El) -> El {
    source_frame_for(crate::layout::dark(), body, gutter, wrap, anchor_watch)
}

fn source_frame_for(dark: bool, body: El, gutter: El, wrap: bool, anchor_watch: El) -> El {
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

pub(crate) fn code_kit(dark: bool) -> crate::KitRef {
    if let Some(palette) = crate::palettes::effective(dark) {
        return match palette {
            crate::palettes::ResolvedPalette::BuiltIn(palette) => {
                crate::KitRef::static_kit(palette.code_kit())
            }
            crate::palettes::ResolvedPalette::Custom(palette) => {
                crate::KitRef::dynamic(palette, crate::kit::DynamicKit::Code)
            }
        };
    }
    static KITS: [OnceLock<Box<rune_kit::Kit>>; 2] = [const { OnceLock::new() }; 2];
    crate::KitRef::static_kit(
        KITS[usize::from(dark)]
            .get_or_init(|| build_code_kit(dark, &kit(dark), tokens(dark).color("surface-inset"))),
    )
}

const SAVE: rune::Icon = rune::Icon {
    name: "lucide-save",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M15.2 3a2 2 0 0 1 1.4.6l3.8 3.8a2 2 0 0 1 .6 1.4V19a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z"/><path d="M17 21v-7a1 1 0 0 0-1-1H8a1 1 0 0 0-1 1v7M7 3v4a1 1 0 0 0 1 1h7"/></g>"#,
};

pub fn save<S: 'static>(
    label: &str,
    shortcut: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = crate::layout::dark();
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

/// Destructive confirmation dialog resolved against the active theme palette.
pub fn confirm_danger<S: 'static>(
    message: &str,
    cancel: &str,
    confirm: &str,
    decide: impl Fn(&mut S, bool, &mut Tx) + 'static,
) -> El {
    confirmation_danger(crate::layout::dark(), message, cancel, confirm, decide)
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

#[cfg(test)]
mod editor_behavior_tests {
    use super::*;
    use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};
    use serde_json::Value;

    fn find_a11y<'a>(node: &'a Value, pred: &impl Fn(&Value) -> bool) -> Option<&'a Value> {
        if pred(node) {
            return Some(node);
        }
        node.get("children")
            .and_then(Value::as_array)?
            .iter()
            .find_map(|child| find_a11y(child, pred))
    }

    #[test]
    fn source_editor_wires_edit_submit_key_ime_and_aria_contract() {
        struct Demo {
            edit: TextEdit,
            changes: usize,
            saves: usize,
            dialog: bool,
            decision: Option<bool>,
        }

        fn view(s: &Demo, cx: &mut Cx<Demo>) -> El {
            crate::layout::render(cx, |_| {
                let field = source_editor(
                    "src/lib.rs",
                    &s.edit,
                    "src/lib.rs",
                    true,
                    Some(480.0),
                    None,
                    |s: &mut Demo| &mut s.edit,
                    |s: &mut Demo, _| s.changes += 1,
                    |s: &mut Demo, _| {
                        s.edit.insert("\n");
                        s.changes += 1;
                    },
                    |s: &mut Demo, key, _| {
                        if !s.edit.is_composing()
                            && key.mods.ctrl
                            && matches!(&key.key, Key::Text(ch) if ch.eq_ignore_ascii_case("s"))
                        {
                            s.saves += 1;
                            return true;
                        }
                        false
                    },
                )
                .key("file-editor");
                let base = rune::col().size(520.0, 240.0).child(editor_view(
                    field,
                    &s.edit.text,
                    true,
                    Some(480.0),
                    rune::el(),
                ));
                let mut layers = Vec::new();
                if s.dialog {
                    layers.push(confirm_danger(
                        "Discard unsaved changes?",
                        "Cancel",
                        "Discard",
                        |s: &mut Demo, accept, _| {
                            s.decision = Some(accept);
                            s.dialog = false;
                        },
                    ));
                }
                crate::layout::with_overlays(base, layers)
            })
        }

        let mut rt = Runtime::new(
            Demo {
                edit: TextEdit::new(""),
                changes: 0,
                saves: 0,
                dialog: false,
                decision: None,
            },
            view,
            (520.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let textbox = find_a11y(&tree, &|node| {
            node.get("role").and_then(Value::as_str) == Some("multiline-text-input")
                && node.get("name").and_then(Value::as_str) == Some("src/lib.rs")
        });
        assert!(
            textbox.is_some(),
            "source_editor must expose a named multiline text input"
        );

        // Focus inner source editor, type text, and insert newline via on_submit.
        let input = rt
            .elements()
            .into_iter()
            .find(|node| node.path.contains("/file-editor/") && node.role == "textbox")
            .expect("mounted source editor input");
        let [x, y, w, h] = input.visible;
        rt.pointer_down(x + w / 2.0, y + (h / 2.0).min(8.0));
        rt.pointer_up(x + w / 2.0, y + (h / 2.0).min(8.0));
        rt.frame(0.02);

        rt.key(KeyEvent {
            key: Key::Text("fn main()".into()),
            mods: Mods::default(),
        });
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert_eq!(rt.state.edit.text, "fn main()\n");
        assert!(rt.state.changes >= 2);

        // Custom shortcut fires when not composing and is suppressed during IME composition.
        let save_ev = KeyEvent {
            key: Key::Text("s".into()),
            mods: Mods {
                ctrl: true,
                ..Mods::default()
            },
        };
        rt.key(save_ev.clone());
        rt.frame(0.02);
        assert_eq!(rt.state.saves, 1);

        rt.ime(rune::edit::Ime::Preedit("a".into(), None, Vec::new()));
        rt.frame(0.0);
        assert!(rt.state.edit.is_composing());
        rt.key(save_ev);
        rt.frame(0.02);
        assert_eq!(rt.state.saves, 1);
        rt.ime(rune::edit::Ime::Preedit(String::new(), None, Vec::new()));
        rt.frame(0.0);

        // confirm_danger exposes an alert-dialog and resolves Confirm activation.
        rt.update(|s, _| s.dialog = true);
        rt.frame(0.02);
        let dialog_tree = rt.accessibility_json();
        assert!(
            find_a11y(&dialog_tree, &|node| {
                node.get("role").and_then(Value::as_str) == Some("alert-dialog")
            })
            .is_some(),
            "confirm_danger must expose an alert-dialog"
        );
        let (cx, cy) = rt.find("file-decision-confirm").expect("confirm button");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.02);
        assert_eq!(rt.state.decision, Some(true));
    }
}
