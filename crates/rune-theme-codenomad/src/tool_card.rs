//! Tool-call card, collapsible IO header, Solid JSON highlighting, thin small mono output pane,
//! bottom-left wrap rail, and desktop hover/focus-revealed header actions.
use crate::{
    Space,
    button::Button,
    icon_button, icons, kit,
    layout::{self, Layout, dark},
    tokens, transcript,
};
use rune::{Color, El, ScrollSpec, Span, TextStyle, Tx, col, row, text};
use rune_kit::{ControlSize, syntax};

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
    crate::disclosure::DisclosureHeader::new(expanded)
        .key(toggle_key)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .py(t.space(Space::Xs).px())
        .pr(t.space(Space::Sm).px())
        .hover(crate::disclosure::HoverFill::None)
        .chevron(crate::disclosure::transcript_chevron(expanded))
        .child(transcript::part_header_text(tool_type, detail))
        .child(status)
        .row_pr(t.space(Space::Md).px())
        .row_hover(crate::disclosure::HoverFill::Overlay)
        .instant_hover(true)
        .trailing(pinned_actions)
        .hover_actions_keyed(
            actions_key,
            actions,
            t.space(Space::Xxs).px(),
            reveal_actions,
        )
        .on_toggle(press)
        .build()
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
    let lang = language
        .map(str::trim)
        .filter(|lang| !lang.is_empty())
        .map(|lang| {
            text(lang.to_uppercase())
                .font(io_language_font())
                .color(t.color("text-primary"))
        });
    crate::disclosure::DisclosureHeader::new(expanded)
        .key(toggle_key)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .gap(t.space(Space::Sm).px())
        .px(t.space(Space::Sm).px())
        .chevron(crate::disclosure::transcript_chevron(expanded))
        .child(
            text(title)
                .font(header_title_font())
                .color(t.color("text-primary"))
                .truncate()
                .shrink()
                .min_w(0.0),
        )
        .maybe_child(lang)
        .row_min_h(HEADER_BAR_MIN_HEIGHT)
        .row_gap(t.space(Space::Xs).px())
        .row_pr(t.space(Space::Xs).px())
        .row_fill(t.color("surface-secondary"))
        .maybe_trailing(action_el)
        .on_toggle(press)
        .build()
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
    icon_button::IconButton::toggle(&icons::WRAP_TEXT, label, active)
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
    crate::card::Card::inset()
        .frame_border(crate::card::CardBorder::None)
        .pad_style(crate::card::CardPadding::Regular)
        .no_gap()
        .child(crate::markdown::code_viewport(body, wrap, tool_mono_font()))
        .build()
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

/// Tokenizes JSON (including truncated prefixes) into Solid's exact Shiki token colors.
pub fn json_spans(source: &str, dark: bool) -> Vec<Span> {
    let key_color = Color::srgb(if dark { JSON_DARK_KEY } else { JSON_LIGHT_KEY });
    let string_color = Color::srgb(if dark {
        JSON_DARK_STRING
    } else {
        JSON_LIGHT_STRING
    });
    let literal_color = Color::srgb(if dark {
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

/// Transient copy feedback announced inside [`CopyFooter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyFeedback<'a> {
    Ready(&'a str),
    Copied(&'a str),
    Failed(&'a str),
}

impl<'a> CopyFeedback<'a> {
    fn message(self) -> &'a str {
        match self {
            Self::Ready(msg) | Self::Copied(msg) | Self::Failed(msg) => msg,
        }
    }

    fn is_copied(self) -> bool {
        matches!(self, Self::Copied(_))
    }
}

type ExpandAction<'a, S> = (String, &'a str, bool, Box<dyn Fn(&mut S) + 'static>);
type CopyAction<'a, S> = (
    String,
    &'a str,
    bool,
    Box<dyn Fn(&mut S, &mut Tx) + 'static>,
);

/// Shared tool-card copy and truncated-output footer uniting truncation notice,
/// optional expand action, optional deferred copy button (`CopyButton::deferred()`),
/// and accessible live status feedback (`role="status"`).
pub struct CopyFooter<'a, S: 'static> {
    key: Option<String>,
    notice: Option<&'a str>,
    expand: Option<ExpandAction<'a, S>>,
    expand_error: Option<&'a str>,
    copy: Option<CopyAction<'a, S>>,
    feedback: Option<CopyFeedback<'a>>,
}

impl<'a, S: 'static> Default for CopyFooter<'a, S> {
    fn default() -> Self {
        Self::new()
    }
}

impl<'a, S: 'static> CopyFooter<'a, S> {
    pub fn new() -> Self {
        Self {
            key: None,
            notice: None,
            expand: None,
            expand_error: None,
            copy: None,
            feedback: None,
        }
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn notice(mut self, notice: &'a str) -> Self {
        self.notice = Some(notice);
        self
    }

    pub fn expand_action(
        mut self,
        key: impl Into<String>,
        label: &'a str,
        disabled: bool,
        on_press: impl Fn(&mut S) + 'static,
    ) -> Self {
        self.expand = Some((key.into(), label, disabled, Box::new(on_press)));
        self
    }

    pub fn expand_error(mut self, error: &'a str) -> Self {
        self.expand_error = Some(error);
        self
    }

    pub fn maybe_expand_error(mut self, error: Option<&'a str>) -> Self {
        self.expand_error = error;
        self
    }

    pub fn copy_action(
        mut self,
        key: impl Into<String>,
        label: &'a str,
        disabled: bool,
        on_copy: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> Self {
        self.copy = Some((key.into(), label, disabled, Box::new(on_copy)));
        self
    }

    pub fn feedback(mut self, feedback: CopyFeedback<'a>) -> Self {
        self.feedback = Some(feedback);
        self
    }

    pub fn maybe_feedback(mut self, feedback: Option<CopyFeedback<'a>>) -> Self {
        self.feedback = feedback;
        self
    }

    pub fn build(self) -> Option<El> {
        let mut rows = Vec::new();
        if self.notice.is_some() || self.expand.is_some() {
            let mut status_row = layout::action_row();
            if let Some(notice) = self.notice {
                status_row = status_row.child(text(notice).role("status"));
            }
            if let Some((key, label, disabled, on_press)) = self.expand {
                status_row = status_row.child(
                    Button::secondary(label)
                        .disabled(disabled)
                        .on_press(move |s| on_press(s))
                        .key(key)
                        .build(),
                );
            }
            rows.push(status_row);
        }
        if let Some(error) = self.expand_error {
            rows.push(text(error).role("status"));
        }
        if let Some((key, label, disabled, on_copy)) = self.copy {
            let copied = self.feedback.is_some_and(CopyFeedback::is_copied);
            let mut copy_row = layout::action_row().child(
                icon_button::copy_button_with_state(label, copied, disabled, move |s, tx| {
                    on_copy(s, tx)
                })
                .key(key),
            );
            if let Some(feedback) = self.feedback {
                copy_row = copy_row.child(text(feedback.message()).role("status"));
            }
            rows.push(copy_row);
        } else if let Some(feedback) = self.feedback {
            rows.push(text(feedback.message()).role("status"));
        }
        if rows.is_empty() {
            return None;
        }
        let mut footer = col().full_width().separate(Space::Xs).children(rows);
        if let Some(key) = self.key {
            footer = footer.key(key);
        }
        Some(footer)
    }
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

    #[test]
    fn copy_footer_unifies_copy_expand_aria_feedback_and_disabled_state() {
        #[derive(Default)]
        struct FooterState {
            copies: usize,
            disabled_copies: usize,
            expands: usize,
            disabled_expands: usize,
            copied: bool,
            failed: bool,
        }

        assert!(CopyFooter::<FooterState>::new().build().is_none());

        let mut rt = Runtime::new(
            FooterState::default(),
            |state: &FooterState, cx| {
                layout::render(cx, |_| {
                    let feedback = if state.failed {
                        Some(CopyFeedback::Failed("Copy failed"))
                    } else if state.copied {
                        Some(CopyFeedback::Copied("Copied"))
                    } else {
                        None
                    };
                    let mut root = col().w_full().separate(Space::Sm);
                    if let Some(el) = CopyFooter::new()
                        .key("footer-copy")
                        .copy_action(
                            "copy-steps",
                            "Copy tool output",
                            false,
                            |s: &mut FooterState, _| {
                                s.copies += 1;
                                s.copied = true;
                            },
                        )
                        .maybe_feedback(feedback)
                        .build()
                    {
                        root = root.child(el);
                    }
                    if let Some(el) = CopyFooter::new()
                        .key("footer-copy-disabled")
                        .copy_action(
                            "copy-disabled",
                            "Copy unavailable",
                            true,
                            |s: &mut FooterState, _| {
                                s.disabled_copies += 1;
                            },
                        )
                        .build()
                    {
                        root = root.child(el);
                    }
                    if let Some(el) = CopyFooter::new()
                        .key("footer-expand")
                        .notice("Output too large")
                        .expand_action("expand-out", "Show all", false, |s: &mut FooterState| {
                            s.expands += 1;
                        })
                        .expand_error("Load failed, retry")
                        .build()
                    {
                        root = root.child(el);
                    }
                    if let Some(el) = CopyFooter::new()
                        .key("footer-expand-disabled")
                        .expand_action(
                            "expand-off",
                            "Show all unavailable",
                            true,
                            |s: &mut FooterState| {
                                s.disabled_expands += 1;
                            },
                        )
                        .build()
                    {
                        root = root.child(el);
                    }
                    root
                })
            },
            (480.0, 320.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let els = rt.elements();
        let copy_btn = els
            .iter()
            .find(|e| e.key.as_deref() == Some("copy-steps"))
            .expect("copy button present");
        assert_eq!(copy_btn.role, "button");
        assert_eq!(copy_btn.label.as_deref(), Some("Copy tool output"));
        assert!(copy_btn.focusable);

        let copy_off = els
            .iter()
            .find(|e| e.key.as_deref() == Some("copy-disabled"))
            .expect("disabled copy button present");
        assert_eq!(copy_off.role, "button");
        assert_eq!(copy_off.label.as_deref(), Some("Copy unavailable"));
        assert!(!copy_off.focusable);
        assert!(
            rt.accessibility_tree()
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Copy unavailable") && node.is_disabled()),
            "disabled copy button must expose disabled accessibility state"
        );

        let expand_off = els
            .iter()
            .find(|e| e.key.as_deref() == Some("expand-off"))
            .expect("disabled expand button present");
        assert!(!expand_off.focusable);
        assert!(
            rt.accessibility_tree().nodes.iter().any(|(_, node)| {
                node.label() == Some("Show all unavailable") && node.is_disabled()
            }),
            "disabled expand button must expose disabled accessibility state"
        );

        assert!(
            els.iter()
                .any(|e| e.role == "status" && e.text.as_deref() == Some("Output too large")),
            "truncation notice must expose status role"
        );
        assert!(
            els.iter()
                .any(|e| e.role == "status" && e.text.as_deref() == Some("Load failed, retry")),
            "expand error must expose status role"
        );

        let click = |rt: &mut Runtime<FooterState>, key: &str, t: f64| {
            let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
            rt.pointer_move(x, y);
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(t);
        };

        click(&mut rt, "copy-steps", 0.02);
        assert_eq!(rt.state.copies, 1);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.role == "status" && e.text.as_deref() == Some("Copied")),
            "copied feedback must announce status text"
        );

        rt.update(|_, tx| tx.focus("copy-steps", true));
        rt.frame(0.04);
        rt.key(rune::Key::Enter.into());
        rt.key(rune::Key::Text(" ".into()).into());
        rt.frame(0.06);
        assert_eq!(rt.state.copies, 3);

        click(&mut rt, "copy-disabled", 0.08);
        assert_eq!(rt.state.disabled_copies, 0);

        click(&mut rt, "expand-out", 0.10);
        rt.update(|_, tx| tx.focus("expand-out", true));
        rt.frame(0.12);
        rt.key(rune::Key::Enter.into());
        rt.frame(0.14);
        assert_eq!(rt.state.expands, 2);

        click(&mut rt, "expand-off", 0.16);
        assert_eq!(rt.state.disabled_expands, 0);

        rt.update(|s, _| s.failed = true);
        rt.frame(0.18);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.role == "status" && e.text.as_deref() == Some("Copy failed")),
            "failed copy feedback must announce status text"
        );
    }
}
