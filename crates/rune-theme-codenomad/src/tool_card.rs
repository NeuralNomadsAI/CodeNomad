//! Tool-call card, collapsible IO header, Solid JSON highlighting, thin small mono output pane,
//! bottom-left wrap rail, and desktop hover/focus-revealed header actions.
use crate::{
    Length, Space, TextRole, git_panel, kit,
    layout::{self, Layout, dark},
    tokens, transcript,
};
use rune::{Color, El, ScrollSpec, Span, TextStyle, Tx, col, rich, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, State, syntax};
use std::rc::Rc;

const CHEVRON_SIZE: f32 = 12.0;
const HEADER_BAR_MIN_HEIGHT: f32 = 26.0;
const OUTPUT_RAIL_WIDTH: f32 = 26.0;
const OUTPUT_RAIL_BOTTOM_PAD: f32 = 2.0;

// Exact Shiki JSON token palette used by Solid (`packages/ui/src/lib/markdown.ts:617`):
// `github-dark` in dark mode, `github-light-high-contrast` in light mode.
const JSON_DARK_KEY: u32 = 0x79B8FF;
const JSON_DARK_STRING: u32 = 0x9ECBFF;
const JSON_DARK_LITERAL: u32 = 0x79B8FF;
const JSON_LIGHT_KEY: u32 = 0x024C1A;
const JSON_LIGHT_STRING: u32 = 0x032563;
const JSON_LIGHT_LITERAL: u32 = 0x023B95;

fn focus_outline() -> f32 {
    tokens(dark())
        .metric("windowIconFocus", "outlineWidth")
        .px()
}

fn header_title_font() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let weight = t.number("font-weight-regular").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh)
}

fn io_language_font() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let weight = t.number("font-weight-medium").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    TextStyle::new(size, weight).lh(lh).tracking(size * 0.04)
}

/// Monospace typography matching Solid `.markdown-body pre` / `.tool-call-markdown`
/// (`--font-size-sm` 12px / `--line-height-normal` 18px).
pub fn tool_mono_font() -> TextStyle {
    let t = tokens(dark());
    let size = t.number("font-size-sm").px();
    let weight = t.number("font-weight-regular").px();
    let lh = (size * t.number("line-height-normal").px()).round();
    TextStyle::new(size, weight).lh(lh).mono()
}

fn tool_lines(lines: usize) -> f32 {
    // tool-call.css: --tool-call-line-unit (1.4em) and --tool-call-lines-{compact,large} (15/30).
    lines as f32 * 1.4 * tokens(dark()).number("font-size-xs").px()
}

fn chevron(expanded: bool) -> El {
    let t = tokens(dark());
    crate::disclosure::chevron_rtl(expanded, CHEVRON_SIZE).color(t.color("text-secondary"))
}

/// Tool call header matching Solid `.tool-call-header`: chevron, tool name, detail, status/duration,
/// optional pinned actions (e.g. background while running), and right-side actions revealed on hover
/// or keyboard focus on desktop (always visible on touch).
#[allow(clippy::too_many_arguments)]
pub fn tool_header<S: 'static>(
    toggle_key: String,
    actions_key: String,
    tool_type: &str,
    detail: Option<&str>,
    expanded: bool,
    status: El,
    pinned_actions: Vec<El>,
    actions: Vec<El>,
    reveal_actions: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let outline = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let toggle = row()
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
        .focusable(true)
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(chevron(expanded))
        .child(transcript::part_header_text(tool_type, detail))
        .child(status);
    let mut header = row()
        .w_full()
        .items_center()
        .gap(t.space(Space::Xxs).px())
        .pr(t.space(Space::Md).px())
        .hover_group()
        .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
        .hover(t.color("message-part-hover"))
        .child(toggle)
        .children(pinned_actions);
    if !actions.is_empty() {
        let rest_opacity = if reveal_actions { 1.0 } else { 0.0 };
        header = header.child(
            row()
                .key(actions_key)
                .items_center()
                .gap(t.space(Space::Xxs).px())
                .motion(rune::Spring::NONE)
                .group_opacity(rest_opacity, 1.0)
                .children(actions),
        );
    }
    header
}

/// Borderless tool container with a flush `1px border-base` `surface-code` inset body matching
/// Solid `.tool-call-body` (zero outer padding so IO headers sit edge-to-edge without double borders).
pub fn card(header: El, body: Option<El>, diagnostics: Option<El>) -> El {
    let t = tokens(dark());
    let inset = t.space(Space::Md).px();
    let card = col()
        .w_full()
        .fill(t.color("message-assistant-bg"))
        .child(header);
    let card = if let Some(body) = body {
        card.child(
            col().w_full().px(inset).pb(t.space(Space::Xs).px()).child(
                col()
                    .w_full()
                    .fill(t.color("surface-code"))
                    .border(1.0, t.color("border-base"))
                    .border_layout()
                    .child(body),
            ),
        )
    } else {
        card
    };
    if let Some(diagnostics) = diagnostics {
        card.child(
            col()
                .w_full()
                .px(inset)
                .pb(t.space(Space::Xs).px())
                .child(diagnostics),
        )
    } else {
        card
    }
}

/// Neutral pill metadata chip (`--chip-radius`) for Task tool card agent/model metadata.
pub fn task_meta_chip(label: &str) -> El {
    let t = tokens(dark());
    let size = t.number("font-size-xs").px();
    let weight = t.number("font-weight-medium").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    row()
        .center_y()
        .shrink()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.length(Length::ChipRadius).px())
        .fill(t.color("badge-neutral-bg"))
        .child(
            text(label)
                .font(TextStyle::new(size, weight).lh(lh))
                .color(t.color("text-secondary"))
                .truncate(),
        )
}

/// Task section header pairing a section title (e.g. Prompt / Output) with an optional agent/model chip.
pub fn task_section_header(title: &str, meta: Option<&str>) -> El {
    let t = tokens(dark());
    row()
        .w_full()
        .min_w(0.0)
        .items_center()
        .justify_between()
        .gap(t.space(Space::Sm).px())
        .child(
            text(title)
                .font(t.text(TextRole::Label))
                .color(t.color("text-secondary")),
        )
        .children(meta.map(task_meta_chip))
}

/// Collapsible IO section header matching Solid `.tool-call-io-header`: chevron, title, optional
/// uppercase language label (e.g. `JSON`), and right-side action button.
pub fn io_section_header<S: 'static>(
    toggle_key: String,
    title: &str,
    language: Option<&str>,
    expanded: bool,
    action_el: Option<El>,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let outline = focus_outline();
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    let mut toggle = row()
        .key(toggle_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .px(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .focus_ring(outline, -outline, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(chevron(expanded))
        .child(
            text(title)
                .font(header_title_font())
                .color(t.color("message-part-header-title"))
                .truncate(),
        );
    if let Some(lang) = language.map(str::trim).filter(|lang| !lang.is_empty()) {
        toggle = toggle.child(
            text(lang.to_uppercase())
                .font(io_language_font())
                .color(t.color("text-primary")),
        );
    }
    row()
        .w_full()
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pr(t.space(Space::Xs).px())
        .fill(t.color("surface-secondary"))
        .child(toggle)
        .children(action_el)
}

/// Top-bordered separator between stacked IO sections inside a single `.tool-call-body` frame.
pub fn io_divider(child: El) -> El {
    let t = tokens(dark());
    col()
        .w_full()
        .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(child)
}

/// Bordered IO section box for cards using `transcript::tool_card_framed` alongside a self-bordered
/// diff frame, omitting the shared edge so adjacent sections never stack 2px double borders.
pub fn io_section_box(child: El, top: bool, bottom: bool) -> El {
    let t = tokens(dark());
    col()
        .w_full()
        .fill(t.color("surface-code"))
        .border_sides(
            [
                if top { 1.0 } else { 0.0 },
                1.0,
                if bottom { 1.0 } else { 0.0 },
                1.0,
            ],
            t.color("border-base"),
        )
        .border_layout()
        .child(child)
}

/// Borderless code section (header bar + body) for `!shared_wrap` tools nested inside
/// `tool_card::card`, avoiding nested double borders.
pub fn code_section(language: Option<&str>, actions: Vec<El>, content: El) -> El {
    let t = tokens(dark());
    let label = language
        .map(str::trim)
        .filter(|lang| !lang.is_empty())
        .map(str::to_uppercase);
    let mut section = col().w_full().fill(t.color("surface-code"));
    if label.is_some() || !actions.is_empty() {
        section = section.child(
            row()
                .w_full()
                .min_h(HEADER_BAR_MIN_HEIGHT)
                .items_center()
                .justify_between()
                .gap(t.space(Space::Sm).px())
                .px(t.space(Space::Sm).px())
                .fill(t.color("surface-secondary"))
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
                .border_layout()
                .child(
                    text(label.unwrap_or_default())
                        .font(io_language_font())
                        .color(t.color("text-primary")),
                )
                .child(
                    row()
                        .items_center()
                        .gap(t.space(Space::Xs).px())
                        .children(actions),
                ),
        );
    }
    section.child(content)
}

/// Output body paired with Solid's bottom-left 26px wrap rail (`.tool-call-output-shell` /
/// `.tool-call-output-rail`).
pub fn output_shell(wrap_button: El, body: El) -> El {
    let t = tokens(dark());
    row()
        .w_full()
        .items_stretch()
        .fill(t.color("surface-code"))
        .child(
            col()
                .w(OUTPUT_RAIL_WIDTH)
                .justify_end()
                .items_center()
                .pb(OUTPUT_RAIL_BOTTOM_PAD)
                .child(wrap_button),
        )
        .child(col().grow(1.0).shrink().min_w(0.0).child(body))
}

/// Transparent-background wrap toggle for `.tool-call-output-rail`, matching Solid `tool-call.css:128-148`.
pub fn rail_wrap_button<S: 'static>(
    label: &str,
    active: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let dark = dark();
    let t = tokens(dark);
    let mut k = kit(dark).clone();
    k.elevation.button_neutral = Vec::new();
    k.c.icon_muted = t.color("text-secondary");
    k.c.icon_base = t.color("text-primary");
    k.c.pressed = Color::TRANSPARENT;
    let action = Rc::new(move |s: &mut S, _: &mut Tx| press(s));
    let on_press = action.clone();
    // A toggle: the shared hover fill, the accent icon on hover, the full-strength icon when on.
    IconButton::new(&git_panel::WRAP_TEXT)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(ControlSize::Small)
        .label(label)
        .help(label)
        .pressed(active)
        .state(State::Rest)
        .on_press_tx(move |s, tx| on_press(s, tx))
        .build(&k)
        .on_key(layout::enter_action(action))
}

/// Bounded scrollable tool output container (15 compact / 30 large lines at Solid's 1.4em unit).
pub fn tool_pane(content: El, large: bool) -> El {
    col()
        .w_full()
        .max_h(tool_lines(if large { 30 } else { 15 }))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
}

/// Shared thin small monospace code container used by both syntax-highlighted and ANSI tool output.
pub(crate) fn code_body(body: El, wrap: bool) -> El {
    let t = tokens(dark());
    let body = body
        .font(tool_mono_font())
        .color(t.color("text-primary"))
        .by_line()
        .selectable(true)
        .literal_direction();
    let viewport = if wrap {
        col().full_width().child(body.full_width().wrap_anywhere())
    } else {
        col().full_width().scroll_x().child(body)
    };
    col()
        .full_width()
        .inset_surface()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Md).px())
        .child(viewport)
}

/// Monospace tool input/output block using Solid's thin small font and Shiki JSON palette.
pub fn search_code(
    source: &str,
    language: &str,
    highlight: bool,
    wrap: bool,
    query: Option<crate::timeline::search::Query<'_>>,
) -> El {
    let dark = dark();
    let spans = if highlight {
        if language.eq_ignore_ascii_case("json") {
            json_spans(source, dark)
        } else {
            let mut highlighted = syntax::SyntaxTheme::from_kit(&kit(dark))
                .spans(&syntax::highlight(Some(language), source), 0);
            for span in &mut highlighted {
                span.weight = None;
            }
            highlighted
        }
    } else {
        Vec::new()
    };
    code_body(
        crate::timeline::search::ink(rich(source, spans), source, query),
        wrap,
    )
}

pub(crate) fn srgb_hex(rgb: u32) -> Color {
    let decode = |shift: u32| {
        let c = ((rgb >> shift) & 0xff) as f32 / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    Color {
        r: decode(16),
        g: decode(8),
        b: decode(0),
        a: 1.0,
    }
}

/// Tokenizes JSON (including truncated prefixes) into Solid's exact Shiki token colors.
pub fn json_spans(source: &str, dark: bool) -> Vec<Span> {
    let key_color = srgb_hex(if dark { JSON_DARK_KEY } else { JSON_LIGHT_KEY });
    let string_color = srgb_hex(if dark {
        JSON_DARK_STRING
    } else {
        JSON_LIGHT_STRING
    });
    let literal_color = srgb_hex(if dark {
        JSON_DARK_LITERAL
    } else {
        JSON_LIGHT_LITERAL
    });
    let bytes = source.as_bytes();
    let mut i = 0usize;
    let mut spans = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    if bytes[i] == b'\\' {
                        i = (i + 2).min(bytes.len());
                    } else if bytes[i] == b'"' {
                        i += 1;
                        break;
                    } else {
                        i += 1;
                    }
                }
                let mut lookahead = i;
                while lookahead < bytes.len() && bytes[lookahead].is_ascii_whitespace() {
                    lookahead += 1;
                }
                let color = if bytes.get(lookahead) == Some(&b':') {
                    key_color
                } else {
                    string_color
                };
                spans.push(Span::new(start, i).color(color));
            }
            b'-' | b'0'..=b'9'
                if i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_' =>
            {
                let start = i;
                if bytes[i] == b'-' {
                    if !bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                        i += 1;
                        continue;
                    }
                    i += 1;
                }
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                if bytes.get(i) == Some(&b'.') && bytes.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                    while i < bytes.len() && bytes[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                if matches!(bytes.get(i), Some(b'e' | b'E')) {
                    let mut exp = i + 1;
                    if matches!(bytes.get(exp), Some(b'+' | b'-')) {
                        exp += 1;
                    }
                    if bytes.get(exp).is_some_and(u8::is_ascii_digit) {
                        i = exp;
                        while i < bytes.len() && bytes[i].is_ascii_digit() {
                            i += 1;
                        }
                    }
                }
                spans.push(Span::new(start, i).color(literal_color));
            }
            b't' | b'f' | b'n'
                if i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_' =>
            {
                let kw = if bytes[i..].starts_with(b"true") {
                    Some(4)
                } else if bytes[i..].starts_with(b"false") {
                    Some(5)
                } else if bytes[i..].starts_with(b"null") {
                    Some(4)
                } else {
                    None
                };
                if let Some(len) = kw
                    && !bytes
                        .get(i + len)
                        .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
                {
                    spans.push(Span::new(i, i + len).color(literal_color));
                    i += len;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    spans
}

/// Padded content wrapper inside a flush `.tool-call-body` frame (used for pictures, errors, notices).
pub fn padded_block(child: El) -> El {
    let t = tokens(dark());
    col()
        .w_full()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .child(child)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn tool_mono_font_is_thin_and_small() {
        let font = tool_mono_font();
        assert_eq!(font.size, 12.0);
        assert_eq!(font.line_height, 18.0);
        assert_eq!(font.weight, 400.0);
    }

    #[test]
    fn json_spans_match_solid_shiki_palette_without_bold() {
        let sample = "{\n  \"query\": \"screenshot\",\n  \"limit\": 5,\n  \"ok\": true,\n  \"none\": null\n}";
        let dark_spans = json_spans(sample, true);
        assert_eq!(dark_spans.len(), 8);
        assert!(dark_spans.iter().all(|span| span.weight.is_none()));
        assert_eq!(dark_spans[0].color.unwrap().hex(), "#79b8ffff");
        assert_eq!(dark_spans[1].color.unwrap().hex(), "#9ecbffff");
        assert_eq!(dark_spans[2].color.unwrap().hex(), "#79b8ffff");
        assert_eq!(dark_spans[3].color.unwrap().hex(), "#79b8ffff");
        assert_eq!(dark_spans[5].color.unwrap().hex(), "#79b8ffff");
        assert_eq!(dark_spans[7].color.unwrap().hex(), "#79b8ffff");

        let light_spans = json_spans(sample, false);
        assert_eq!(light_spans[0].color.unwrap().hex(), "#024c1aff");
        assert_eq!(light_spans[1].color.unwrap().hex(), "#032563ff");
        assert_eq!(light_spans[3].color.unwrap().hex(), "#023b95ff");
    }

    #[test]
    fn tool_header_reveals_actions_only_on_hover_or_keyboard_focus_on_desktop() {
        let mut rt = Runtime::new(
            false,
            |reveal: &bool, _| {
                col().w_full().h_full().child(tool_header(
                    "toggle-t".into(),
                    "actions-t".into(),
                    "codenomad_inspect",
                    None,
                    false,
                    transcript::tool_status(transcript::ToolStatus::Completed, "Completed"),
                    Vec::new(),
                    vec![transcript::copy_action("Copy", |_: &mut bool, _| {}).key("copy-t")],
                    *reveal,
                    |_: &mut bool| {},
                ))
            },
            (520.0, 120.0),
            Env::new(true, 1.0),
        );
        let actions_opacity = |rt: &Runtime<bool>| {
            rt.elements()
                .iter()
                .find(|e| e.key.as_deref() == Some("actions-t"))
                .unwrap()
                .opacity
        };
        rt.frame(0.0);
        rt.pointer_move(400.0, 100.0);
        rt.frame(0.0);
        assert_eq!(actions_opacity(&rt), 0.0, "desktop actions hidden at rest");

        let (tx, ty) = rt.find("toggle-t").unwrap();
        rt.pointer_move(tx, ty);
        rt.frame(0.0);
        assert_eq!(
            actions_opacity(&rt),
            1.0,
            "desktop actions visible on hover"
        );

        rt.pointer_move(400.0, 100.0);
        rt.frame(0.0);
        assert_eq!(
            actions_opacity(&rt),
            0.0,
            "actions hide when pointer leaves"
        );

        rt.update(|_, tx| tx.focus("copy-t", true));
        rt.frame(0.0);
        assert_eq!(
            actions_opacity(&rt),
            1.0,
            "actions reveal on keyboard focus"
        );

        rt.update(|_, tx| tx.focus("copy-t", false));
        rt.frame(0.0);
        assert_eq!(
            actions_opacity(&rt),
            0.0,
            "pointer focus without hover stays hidden"
        );

        rt.update(|reveal, _| *reveal = true);
        rt.frame(0.0);
        assert_eq!(
            actions_opacity(&rt),
            1.0,
            "touch/mobile keeps actions visible at rest"
        );
    }

    #[test]
    fn output_shell_places_wrap_toggle_at_bottom_left() {
        let mut rt = Runtime::new(
            (),
            |_: &(), _| {
                output_shell(
                    rail_wrap_button("Disable word wrap", true, |_: &mut ()| {}).key("wrap-btn"),
                    tool_pane(
                        search_code("line 1\nline 2\nline 3\nline 4", "text", false, true, None),
                        false,
                    )
                    .key("body-pane"),
                )
            },
            (520.0, 240.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let wrap = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("wrap-btn"))
            .unwrap()
            .rect;
        let body = rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some("body-pane"))
            .unwrap()
            .rect;
        assert!(
            wrap[0] + wrap[2] <= body[0] + 1.0,
            "wrap toggle sits in left rail beside body: wrap={wrap:?}, body={body:?}"
        );
        assert!(
            wrap[1] + wrap[3] >= body[1] + body[3] - 4.0,
            "wrap toggle sits at bottom of output rail: wrap={wrap:?}, body={body:?}"
        );
    }

    #[test]
    fn ansi_tool_output_matches_thin_small_mono_geometry() {
        const SAMPLE: &str = "line 1\nline 2\nline 3\nline 4";
        const COLORED: &str = "\u{1b}[32mline 1\u{1b}[0m\nline 2\nline 3\nline 4";
        let measure = |mode: u8| {
            let mut rt = Runtime::new(
                mode,
                |mode: &u8, _| {
                    let body = match mode {
                        0 => search_code(SAMPLE, "text", false, true, None),
                        1 => crate::ansi::search_code(COLORED, true, None),
                        _ => {
                            let mut stream = crate::ansi::Stream::default();
                            stream.code(COLORED, true, None)
                        }
                    };
                    col().w_full().child(body.key("pane"))
                },
                (520.0, 400.0),
                Env::new(true, 1.0),
            );
            rt.frame(0.0);
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("pane"))
                .unwrap()
                .rect[3]
        };
        let plain_h = measure(0);
        let ansi_h = measure(1);
        let live_h = measure(2);
        assert!(
            (plain_h - ansi_h).abs() < 0.5 && (plain_h - live_h).abs() < 0.5,
            "plain={plain_h}, ansi={ansi_h}, live={live_h} must share 12px/18px mono height"
        );
    }

    #[test]
    fn tool_mono_font_matches_solid_12px_18px_geometry() {
        layout::with_appearance(true, || {
            let font = tool_mono_font();
            assert_eq!(font.size, 12.0, "shell/code mono font must be 12px");
            assert_eq!(
                font.line_height, 18.0,
                "shell/code mono line-height must be 18px"
            );
            assert_eq!(
                font,
                TextStyle::new(12.0, font.weight).lh(18.0).mono(),
                "tool output font must be monospace"
            );
        });
    }

    #[test]
    fn tool_card_and_header_right_margin_match_reasoning_card() {
        let mut rt = Runtime::new(
            (),
            |_: &(), _| {
                col()
                    .w_full()
                    .child(transcript::reasoning_card(
                        transcript::reasoning_header(
                            "reasoning-toggle".into(),
                            "Reasoning",
                            text("Thinking"),
                            None,
                            vec![
                                transcript::copy_action("Copy", |_: &mut (), _| {})
                                    .key("reasoning-copy"),
                            ],
                            true,
                            true,
                            false,
                            |_: &mut ()| {},
                        ),
                        Some(text("Thought body").key("reasoning-body")),
                    ))
                    .child(card(
                        tool_header(
                            "tool-toggle".into(),
                            "tool-actions".into(),
                            "Shell",
                            None,
                            true,
                            transcript::tool_status(transcript::ToolStatus::Completed, "Completed"),
                            Vec::new(),
                            vec![
                                transcript::copy_action("Copy", |_: &mut (), _| {})
                                    .key("tool-copy"),
                            ],
                            true,
                            |_: &mut ()| {},
                        ),
                        Some(col().w_full().key("tool-body").child(text("output"))),
                        Some(col().w_full().key("tool-diag").child(text("diag"))),
                    ))
            },
            (520.0, 400.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let inset = tokens(true).space(Space::Md).px();
        let right_edge = |key: &str| {
            let rect = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing element {key}"))
                .rect;
            rect[0] + rect[2]
        };
        let expected_right = 520.0 - inset;
        let reasoning_copy_right = right_edge("reasoning-copy");
        let tool_copy_right = right_edge("tool-copy");
        let tool_body_right = right_edge("tool-body");
        let tool_diag_right = right_edge("tool-diag");
        assert!(
            (tool_copy_right - reasoning_copy_right).abs() <= 1.0,
            "tool header right edge ({tool_copy_right}) must match reasoning header ({reasoning_copy_right})"
        );
        assert!(
            (tool_body_right - expected_right).abs() <= 2.0,
            "tool body right edge ({tool_body_right}) must leave Space::Md ({inset}px) margin like reasoning card (expected <= {expected_right})"
        );
        assert!(
            (tool_diag_right - expected_right).abs() <= 1.0,
            "tool diagnostics right edge ({tool_diag_right}) must leave Space::Md ({inset}px) margin (expected {expected_right})"
        );
    }
}
