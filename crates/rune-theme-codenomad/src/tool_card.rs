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
use rune_kit::syntax;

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
fn tool_mono_font() -> TextStyle {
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

pub fn timed_status(status: El, duration: Option<String>) -> El {
    transcript::duration_row(status.grow(1.0).shrink().min_w(0.0), duration, Space::Xs)
}

/// Tool call header: chevron, tool name/detail, right-side status/duration, optional pinned
/// running actions (e.g. background), and row actions.
///
/// On wide desktop (`!persistent_actions`), status sits inside the disclosure trigger in a
/// fixed-width inline-end slot so rows align at rest (keeping status/duration clickable and part
/// of the toggle's accessible name, with a spacer reserving room for any `pinned_actions` on its
/// inline-start side). Pinned and hover/focus actions render in a single out-of-flow sibling
/// overlay pinned to all edges so RTL mirrors `.pr(row_pr)` and `.justify_end()` to the inline-end
/// edge. Hovering or focusing swaps the entire status block (icon, label, timer) for the action
/// buttons inside that same slot, never overlapping the title or any pinned running action. When
/// `pinned_actions` is set without `actions`, an empty `slot_width` spacer keeps pinned actions
/// clear of the status slot. On narrow/touch/floating layouts (`persistent_actions`), status sizes
/// naturally inside the toggle trigger beside pinned actions and the persistent overflow menu.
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
    persistent_actions: bool,
    press: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let row_pr = t.space(Space::Md).px();
    let trigger_gap = t.space(Space::Xs).px();
    let action_gap = t.space(Space::Xxs).px();
    let header = crate::disclosure::DisclosureHeader::new(expanded)
        .key(toggle_key)
        .min_h(HEADER_BAR_MIN_HEIGHT)
        .py(t.space(Space::Xs).px())
        .hover(crate::disclosure::HoverFill::None)
        .chevron(crate::disclosure::transcript_chevron(expanded))
        .child(transcript::part_header_text(tool_type, detail))
        .row_pr(row_pr)
        .row_hover(crate::disclosure::HoverFill::Overlay)
        .instant_hover(true)
        .on_toggle(press);

    if persistent_actions {
        return header
            .pr(t.space(Space::Sm).px())
            .child(status)
            .trailing(pinned_actions)
            .hover_actions_keyed(actions_key, actions, action_gap, true)
            .build();
    }

    let has_pinned = !pinned_actions.is_empty();
    let has_actions = !actions.is_empty();
    let btn_w = t.length(crate::Length::IconButton).px();
    let buttons_width = |count: usize| -> f32 {
        if count == 0 {
            0.0
        } else {
            count as f32 * btn_w + count.saturating_sub(1) as f32 * action_gap
        }
    };
    let pinned_width = buttons_width(pinned_actions.len());
    let actions_width = buttons_width(actions.len());
    let slot_width = transcript::tool_status_width().max(actions_width);
    let mut status_slot = row()
        .w(slot_width)
        .items_center()
        .child(status.grow(1.0).shrink().min_w(0.0));
    if has_actions {
        status_slot = status_slot
            .motion(rune::Spring::NONE)
            .group_opacity(if reveal_actions { 0.0 } else { 1.0 }, 0.0);
    }
    let overlay = (has_pinned || has_actions).then(|| {
        let mut layer = row()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pr(row_pr)
            .items_center()
            .justify_end()
            .gap(trigger_gap);
        if has_pinned {
            layer = layer.child(
                row()
                    .items_center()
                    .gap(action_gap)
                    .children(pinned_actions),
            );
        }
        let actions_slot = if has_actions {
            row()
                .key(actions_key)
                .w(slot_width)
                .items_center()
                .justify_end()
                .gap(action_gap)
                .motion(rune::Spring::NONE)
                .group_opacity(if reveal_actions { 1.0 } else { 0.0 }, 1.0)
                .children(actions)
        } else {
            row().w(slot_width)
        };
        layer.child(actions_slot)
    });
    header
        .maybe_child(has_pinned.then(|| row().w(pinned_width)))
        .child(status_slot)
        .maybe_trailing(overlay)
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
        .profile(icon_button::IconButtonProfile::RowInline)
        .activate_on_space(false)
        .on_press_tx(move |s, _| press(s))
        .build()
}

fn bounded_tool_pane(content: El, large: bool, max_height: Option<f32>, stick_bottom: bool) -> El {
    let default_max = tool_lines(if large { 30 } else { 15 });
    let max_h = max_height
        .filter(|h| h.is_finite() && *h > 0.0)
        .map_or(default_max, |h| default_max.min(h));
    col()
        .w_full()
        .max_h(max_h)
        .scroll(ScrollSpec { stick_bottom })
        .child(content)
}

/// Shell output: up to 30 lines, but at most 45% of the window so the conversation around it
/// stays visible, and never less than the compact 15. The window is the reference because the
/// conversation's own height changes while a prompt is being typed. `follow` keeps the newest
/// line in view until the reader scrolls up.
pub fn shell_output_pane(content: El, follow: bool) -> El {
    let max_h = rune::memo::window_height().map(|h| (h * 0.45).max(tool_lines(15)));
    bounded_tool_pane(content, true, max_h, follow)
}

/// Bounded scrollable tool output container (15 compact / 30 large lines at Solid's 1.4em unit).
pub fn tool_pane(content: El, large: bool) -> El {
    bounded_tool_pane(content, large, None, false)
}

/// Keyboard-focusable bounded scrollable reading pane (`role="region"` with localized label, inset
/// focus ring, and outer viewport height cap so keyboard paging stays inside an enclosing scroll
/// region without skipping clipped lines).
pub fn readable_tool_pane(content: El, large: bool, label: &str, max_height: f32) -> El {
    let pane = bounded_tool_pane(content, large, Some(max_height), false)
        .role("region")
        .label(label)
        .focusable(true);
    crate::list_row::apply_focus_ring(pane, dark(), crate::list_row::RowFocusRing::Default)
        .focus_ring_radius(0.0)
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
fn json_spans(source: &str, dark: bool) -> Vec<Span> {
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
#[path = "tool_card_tests.rs"]
mod tests;
