//! Tool-call card, collapsible IO header, Solid JSON highlighting, thin small mono output pane,
//! bottom-left wrap rail, and desktop hover/focus-revealed header actions.
use crate::{
    Space, git_panel, kit,
    layout::{self, Layout, dark},
    tokens, transcript,
};
use rune::{Color, El, ScrollSpec, Span, TextStyle, Tx, col, row, text};
use rune_kit::{ControlSize, syntax};
use std::rc::Rc;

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
        .on_press(move |s: &mut S, tx: &mut rune::Tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(crate::disclosure::transcript_chevron(expanded))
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
                crate::card::Card::code()
                    .pad_style(crate::card::CardPadding::None)
                    .no_gap()
                    .child(body)
                    .build(),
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
    crate::chip::metadata(label)
}

/// Task section header pairing a section title (e.g. Prompt / Output) with an optional agent/model chip.
pub fn task_section_header(title: &str, meta: Option<&str>) -> El {
    crate::section_header::SectionHeader::new(title)
        .scale(crate::section_header::HeaderScale::Label)
        .heading_role(false)
        .wrap_row(false)
        .maybe_trailing(meta.map(task_meta_chip))
        .build()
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
        .on_press(move |s: &mut S, tx: &mut rune::Tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .child(crate::disclosure::transcript_chevron(expanded))
        .child(
            text(title)
                .font(header_title_font())
                .color(t.color("message-part-header-title"))
                .truncate()
                .shrink()
                .min_w(0.0),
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
    crate::icon_button::IconButton::toggle(&git_panel::WRAP_TEXT, label, active)
        .control_size(ControlSize::Small)
        .activate_on_space(false)
        .on_press_tx(move |s, _| press(s))
        .build()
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
    col()
        .full_width()
        .inset_surface()
        .pad(Space::Md)
        .child(crate::markdown::code_viewport(body, wrap, tool_mono_font()))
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
            let mut highlighted = syntax::SyntaxTheme::from_kit(&kit(dark)).spans(
                &syntax::Highlighter::builtin().highlight(Some(language), source),
                0,
            );
            for span in &mut highlighted {
                span.weight = None;
            }
            highlighted
        }
    } else {
        Vec::new()
    };
    // Keep the text leaf at the same path as live ANSI output so a selection
    // survives when a command completes.
    code_body(
        crate::timeline::search::ink(rune::rich(source, spans), source, query),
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
    fn io_section_header_keeps_toggle_and_copy_distinct_and_formats_language() {
        #[derive(Default)]
        struct State {
            expanded: bool,
            copies: usize,
        }

        let mut rt = Runtime::new(
            State::default(),
            |state: &State, _| {
                col()
                    .w_full()
                    .child(io_section_header(
                        "toggle-input".into(),
                        "Tool Input",
                        Some(" json "),
                        state.expanded,
                        Some(
                            transcript::copy_action("Copy tool input", |s: &mut State, _| {
                                s.copies += 1;
                            })
                            .key("copy-input"),
                        ),
                        |s: &mut State| s.expanded = !s.expanded,
                    ))
                    .child(io_section_header(
                        "toggle-output".into(),
                        "Tool Output",
                        None,
                        true,
                        None,
                        |_: &mut State| {},
                    ))
            },
            (520.0, 160.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json().to_string();
        assert!(tree.contains("Tool Input"), "{tree}");
        assert!(tree.contains("\"JSON\""), "{tree}");
        assert!(tree.contains("Tool Output"), "{tree}");
        assert!(rt.find("toggle-output").is_some());

        let (cx, cy) = rt.find("copy-input").expect("copy button");
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.016);
        assert_eq!(rt.state.copies, 1);
        assert!(!rt.state.expanded, "copy must not expand collapsed section");

        let (tx, ty) = rt.find("toggle-input").expect("input toggle");
        rt.pointer_move(tx, ty);
        rt.pointer_down(tx, ty);
        rt.pointer_up(tx, ty);
        rt.frame(0.016);
        assert!(rt.state.expanded, "toggle press must expand section");
        assert_eq!(rt.state.copies, 1);

        let (cx, cy) = rt.find("copy-input").expect("copy button");
        rt.pointer_move(cx, cy);
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.016);
        assert_eq!(rt.state.copies, 2);
        assert!(rt.state.expanded, "copy must not collapse expanded section");

        rt.update(|_, tx| tx.focus("toggle-input", true));
        rt.frame(0.016);
        rt.key(rune::Key::Enter.into());
        rt.frame(0.016);
        assert!(!rt.state.expanded, "Enter on toggle must collapse section");
        assert_eq!(rt.state.copies, 2);
    }
}
