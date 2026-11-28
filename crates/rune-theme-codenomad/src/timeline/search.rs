use crate::{
    Space,
    layout::{self, Layout},
    tokens,
};
use rune::{El, ScrollSpec};
use std::ops::Range;

#[derive(Clone, Copy)]
pub struct Query<'a> {
    pub terms: &'a [String],
    pub ranked: bool,
    pub active: bool,
    pub claimed: Option<&'a std::cell::Cell<bool>>,
}

impl Query<'_> {
    pub fn matches(self, text: &str) -> bool {
        !self.ranges(text, 1).is_empty()
    }

    pub(crate) fn ranges(self, text: &str, limit: usize) -> Vec<Range<usize>> {
        if self.ranked {
            return ranked_ranges(text, self.terms, limit);
        }
        let Some(phrase) = self.terms.first().filter(|term| !term.is_empty()) else {
            return Vec::new();
        };
        let fold_char = |ch: char| match ch {
            '\u{17f}' => 's',
            'ς' => 'σ',
            _ => ch,
        };
        let needle: String = phrase
            .chars()
            .flat_map(|ch| ch.to_lowercase().map(fold_char))
            .collect();
        if text.is_ascii() {
            return text
                .to_ascii_lowercase()
                .match_indices(&needle)
                .take(limit)
                .map(|(start, _)| start..start + needle.len())
                .collect();
        }
        let folded: String = text
            .chars()
            .flat_map(|ch| ch.to_lowercase().map(fold_char))
            .collect();
        // Map expanding folds back to whole original UTF-8 characters.
        let mut offsets = text
            .char_indices()
            .scan(0, |at, (source, ch)| {
                let start = *at;
                *at += ch
                    .to_lowercase()
                    .map(|c| fold_char(c).len_utf8())
                    .sum::<usize>();
                Some((start, *at, source, source + ch.len_utf8()))
            })
            .peekable();
        folded
            .match_indices(&needle)
            .take(limit)
            .filter_map(|(start, _)| {
                let mut first = None;
                let mut last = None;
                while let Some(&(from, to, left, right)) = offsets.peek() {
                    if from >= start + needle.len() {
                        break;
                    }
                    if to > start {
                        first.get_or_insert(left);
                        last = Some(right);
                        if to >= start + needle.len() {
                            break;
                        }
                    }
                    offsets.next();
                }
                Some(first?..last?)
            })
            .collect()
    }
}

/// Paint only the text given by the renderer, after clipping and ANSI decoding.
pub fn ink(el: El, text: &str, query: Option<Query<'_>>) -> El {
    let Some(query) = query else {
        return el;
    };
    let t = tokens(layout::dark());
    el.text_highlights(
        query
            .ranges(text, 512)
            .into_iter()
            .enumerate()
            .map(|(i, range)| {
                if query.active
                    && i == 0
                    && query.claimed.is_none_or(|claimed| !claimed.replace(true))
                {
                    rune::TextHighlight::new(range, t.color("transcript-search-active"))
                        .radius(0.0)
                        .color(t.color("transcript-search-active-ink"))
                        .key("history-search-match")
                } else {
                    rune::TextHighlight::new(range, t.color("transcript-search-mark")).radius(0.0)
                }
            }),
    )
}

pub fn terms(query: &str) -> Vec<String> {
    let mut words: Vec<_> = query
        .split(|ch: char| !word(ch))
        .filter(|part| part.chars().count() > 1)
        .collect();
    words.sort_by_key(|part| std::cmp::Reverse(part.encode_utf16().count()));
    let mut unique = Vec::<String>::new();
    for part in words {
        if !unique
            .iter()
            .any(|old| old.chars().map(fold).eq(part.chars().map(fold)))
        {
            unique.push(part.into());
            if unique.len() == 6 {
                break;
            }
        }
    }
    unique
}

fn fold(ch: char) -> char {
    match ch {
        '\u{17f}' => 's',
        'ς' => 'σ',
        '\u{130}' => '\u{130}',
        _ => ch.to_lowercase().next().unwrap_or(ch),
    }
}
fn word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

#[cfg(test)]
fn ranges(text: &str, terms: &[String]) -> Vec<std::ops::Range<usize>> {
    ranked_ranges(text, terms, 512)
}

fn ranked_ranges(text: &str, terms: &[String], limit: usize) -> Vec<Range<usize>> {
    if terms.is_empty() {
        return Vec::new();
    }
    fn end_of_word(text: &str, at: usize) -> usize {
        text[at..]
            .find(|ch: char| !word(ch))
            .map_or(text.len(), |n| at + n)
    }
    let mut ranges = Vec::new();
    let mut at = 0;
    while let Some(next) = text[at..].find(word) {
        at += next;
        let end = end_of_word(text, at);
        if terms
            .iter()
            .any(|term| term.chars().map(fold).eq(text[at..end].chars().map(fold)))
        {
            ranges.push(at..end);
            if ranges.len() == limit {
                break;
            }
        }
        at = end;
    }
    ranges
}

pub fn excerpt(text: &str, terms: &[String]) -> El {
    ink(
        rune::text(text).wrap(),
        text,
        Some(Query {
            terms,
            ranked: true,
            active: false,
            claimed: None,
        }),
    )
}

pub fn result_button(text: &str, terms: &[String], selected: bool) -> El {
    let t = tokens(layout::dark());
    rune::row()
        .w_full()
        .pad(Space::Sm)
        .hover(t.color("surface-hover-overlay"))
        .fill(if selected {
            t.color("surface-hover-overlay")
        } else {
            rune::Color::TRANSPARENT
        })
        .role("button")
        .focusable(true)
        .label(text)
        .child(excerpt(text, terms).a11y_hidden())
}

const POPOVER_MAX_WIDTH: f32 = 608.0; // Solid message-section.css:297 max-width: 38rem.

static CHEVRON_UP: rune::Icon = rune::Icon {
    name: "lucide-chevron-up",
    view: 24.0,
    body: r#"<path d="m18 15-6-6-6 6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

static CHEVRON_DOWN: rune::Icon = rune::Icon {
    name: "lucide-chevron-down",
    view: 24.0,
    body: r#"<path d="m6 9 6 6 6-6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub fn panel() -> El {
    let t = tokens(layout::dark());
    rune::col()
        .w_full()
        .max_w(POPOVER_MAX_WIDTH)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
}

pub fn toolbar_row(children: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    rune::row()
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .center_y()
        .gap(t.space(Space::Xs).px())
        .fill(t.color("surface-chrome"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .children(children)
}

pub fn search_row(children: impl IntoIterator<Item = El>, has_body: bool) -> El {
    let t = tokens(layout::dark());
    let row = rune::row()
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .center_y()
        .gap(t.space(Space::Xs).px())
        .children(children);
    if has_body {
        row.border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
    } else {
        row
    }
}

pub fn count_label(text: impl Into<String>) -> El {
    let t = tokens(layout::dark());
    rune::text(text.into())
        .role("status")
        .text_role(crate::TextRole::Small)
        .color(t.color("text-secondary"))
        .shrink()
}

pub fn nav_button<S: 'static>(
    next: bool,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let glyph = if next { &CHEVRON_DOWN } else { &CHEVRON_UP };
    rune_kit::IconButton::new(glyph)
        .label(label)
        .help(label)
        .variant(rune_kit::IconButtonVariant::Neutral)
        .state(if disabled {
            rune_kit::State::Disabled
        } else {
            rune_kit::State::Rest
        })
        .on_press_tx(press)
        .build(&crate::kit(dark))
        .border(1.0, t.color("border-base"))
}

pub fn floating(panel: El, position: Option<[f32; 2]>, host: [f32; 4], height: f32) -> El {
    let t = tokens(layout::dark());
    let inset = t.space(Space::Sm).px();
    let [left, top, w, h] = host;
    if w <= inset * 2.0 || h <= inset * 2.0 {
        return rune::col()
            .pin(Some(inset), Some(inset), Some(inset), None)
            .items_center()
            .child(panel);
    }
    let width = (w - 2.0 * inset).min(POPOVER_MAX_WIDTH);
    let available = h - 2.0 * inset;
    let [x, y] = position.unwrap_or([left + (w - width) / 2.0, top + inset]);
    panel.w(width).max_h(available).pin(
        Some((x - left).clamp(inset, (w - width - inset).max(inset))),
        Some((y - top).clamp(inset, (h - height.min(available) - inset).max(inset))),
        None,
        None,
    )
}

pub fn close<S: 'static>(label: &str, action: impl Fn(&mut S, &mut rune::Tx) + 'static) -> El {
    let dark = layout::dark();
    crate::window_control::close_button(dark, false)
        .hover(tokens(dark).color("surface-interactive-hover"))
        .role("button")
        .focusable(true)
        .label(label)
        .on_press_tx(action)
}

pub fn scope_picker(key: &str, options: &[&str], label: String) -> rune_kit::Select {
    rune_kit::Select::new(key, options)
        .label(label)
        .step_closed(true)
}

pub fn build_scope(picker: rune_kit::Select, layer: &mut Vec<El>) -> El {
    picker.build(&crate::kit(layout::dark()), layer)
}

pub fn technical<S: 'static>(checked: bool, label: &str, action: impl Fn(&mut S) + 'static) -> El {
    rune_kit::Checkbox::new(checked)
        .label(label)
        .on_toggle(action)
        .build(&crate::kit(layout::dark()))
        .min_w(0.0)
        .shrink()
}

pub enum WindowDrag {
    Start,
    Move([f32; 2]),
    End(Option<[f32; 2]>),
}

pub fn drag_handle<S: 'static>(drag: impl Fn(&mut S, WindowDrag, &mut rune::Tx) + 'static) -> El {
    rune::row()
        .grow(1.0)
        .min_w(0.0)
        .h(28.0)
        .cursor(rune::Cursor::Grab)
        .preserve_focus_on_press(true)
        .touch_drags_at_once()
        .on_drag(move |s, gesture, tx| {
            let at = [gesture.dx, gesture.dy];
            let event = match gesture.phase {
                rune::Phase::Down => WindowDrag::Start,
                rune::Phase::Move => WindowDrag::Move(at),
                rune::Phase::Up => WindowDrag::End((!gesture.cancelled()).then_some(at)),
            };
            drag(s, event, tx)
        })
}

pub fn toggle<S: 'static>(
    label: &str,
    open: bool,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let k = crate::shell::icon_toggle_kit(dark, open);
    rune_kit::IconButton::new(&crate::shell::icons::SEARCH)
        .label(label)
        .help(label)
        .variant(rune_kit::IconButtonVariant::GhostMuted)
        .expanded(open)
        .on_press_tx(press)
        .build(&k)
}

pub fn body(has_content: bool) -> El {
    let t = tokens(layout::dark());
    let base = rune::col().w_full().min_h(0.0).shrink().scroll(ScrollSpec {
        stick_bottom: false,
    });
    if has_content {
        base.px(t.space(Space::Sm).px())
            .py(t.space(Space::Sm).px())
            .separate(Space::Sm)
    } else {
        base
    }
}

pub fn announce(tx: &mut rune::Tx, hint: String) {
    tx.announce(hint, rune::LiveRegion::Polite);
}

pub fn results() -> El {
    rune::col().w_full()
}

pub fn preview(
    title: &str,
    worktree: Option<&str>,
    age: Option<String>,
    open: El,
    blocks: El,
) -> El {
    let t = tokens(layout::dark());
    let header = layout::action_row()
        .child(rune::text(title).text_role(crate::TextRole::Label))
        .children(worktree.map(|label| {
            rune::text(label)
                .text_role(crate::TextRole::Small)
                .color(t.color("text-secondary"))
        }))
        .children(age.map(|label| {
            rune::text(label)
                .role("time")
                .color(t.color("text-secondary"))
        }))
        .child(open);
    rune::col()
        .w_full()
        .shrink()
        .min_h(0.0)
        .role("group")
        .label(title)
        .child(header)
        .child(blocks)
}

#[cfg(test)]
#[test]
fn unicode_terms_highlight_complete_words_without_rewriting_the_excerpt() {
    let terms = terms("ÉTÉ été Français İstanbul İSTANBUL");
    assert_eq!(terms, ["Français", "İstanbul", "ÉTÉ"]);
    let text = "été, sureté, FRANÇAIS et İstanbul; Istanbul";
    assert_eq!(
        ranges(text, &terms)
            .into_iter()
            .map(|r| &text[r])
            .collect::<Vec<_>>(),
        ["été", "FRANÇAIS", "İstanbul"]
    );
    let greek = vec!["λογοσ".to_string()];
    let literal = Query {
        terms: &greek,
        ranked: false,
        active: false,
        claimed: None,
    };
    assert_eq!(literal.ranges("Ο ΛΟΓΟΣ", 4).len(), 1);
}
