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

pub fn normalize_excerpt(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_ascii_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

pub fn excerpt(text: &str, terms: &[String], ranked: bool) -> El {
    let query = (!terms.is_empty()).then_some(Query {
        terms,
        ranked,
        active: false,
        claimed: None,
    });
    ink(
        rune::text(text).w_full().min_w(0.0).wrap_anywhere(),
        text,
        query,
    )
}

pub fn result_button(kind: &str, text: &str, terms: &[String], ranked: bool, selected: bool) -> El {
    let t = tokens(layout::dark());
    let normalized = normalize_excerpt(text);
    let label = if normalized.is_empty() {
        kind.to_owned()
    } else {
        format!("{kind} {normalized}")
    };
    rune::col()
        .w_full()
        .min_w(0.0)
        .pad(Space::Sm)
        .gap(t.space(Space::Xs).px())
        .hover(t.color("surface-hover-overlay"))
        .fill(if selected {
            t.color("surface-hover-overlay")
        } else {
            rune::Color::TRANSPARENT
        })
        .role("button")
        .focusable(true)
        .label(label)
        .child(
            rune::text(kind)
                .w_full()
                .min_w(0.0)
                .text_role(crate::TextRole::Small)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        )
        .child(excerpt(&normalized, terms, ranked).a11y_hidden())
}

const POPOVER_MAX_WIDTH: f32 = 608.0; // Solid message-section.css:297 max-width: 38rem.
const RESULTS_MAX_HEIGHT: f32 = 288.0; // Solid history-search.css:11 max-height: 18rem.
const PREVIEW_MAX_HEIGHT: f32 = 256.0; // Solid history-search.css:111 max-height: 16rem.

use crate::icons::{CHEVRON_DOWN, CHEVRON_UP};

pub fn panel() -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = crate::kit(dark);
    k.elevate(
        rune::col()
            .w_full()
            .max_w(POPOVER_MAX_WIDTH)
            .fill(t.color("surface-overlay"))
            .border(1.0, t.color("border-base")),
        &k.elevation.md,
    )
}

pub fn toolbar_row(children: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    rune::row()
        .key("history-search-toolbar")
        .w_full()
        .min_w(0.0)
        .min_h(46.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .center_y()
        .gap(t.space(Space::Sm).px())
        .fill(t.color("surface-overlay"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .children(children)
}

pub fn toolbar_stacked(top: impl IntoIterator<Item = El>, bottom: El) -> El {
    let t = tokens(layout::dark());
    rune::col()
        .key("history-search-toolbar")
        .w_full()
        .min_w(0.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .gap(t.space(Space::Xs).px())
        .fill(t.color("surface-overlay"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .border_layout()
        .child(
            rune::row()
                .w_full()
                .min_w(0.0)
                .center_y()
                .gap(t.space(Space::Sm).px())
                .children(top),
        )
        .child(rune::row().w_full().min_w(0.0).center_y().child(bottom))
}

pub fn toolbar_wraps(host_width: f32) -> bool {
    host_width > 0.0 && host_width < 520.0
}

/// Borderless query input matching Solid `.modal-search-input` inside `.modal-search-container`.
pub fn build_query(input: rune_kit::TextInput) -> El {
    let mut k = crate::field_kit(layout::dark()).clone();
    k.c.bg_base = rune::Color::TRANSPARENT;
    k.c.hover = rune::Color::TRANSPARENT;
    k.c.border_focus = rune::Color::TRANSPARENT;
    k.elevation = k.elevation.with_input(Vec::new());
    input.build(&k)
}

pub fn search_row(children: impl IntoIterator<Item = El>, has_body: bool) -> El {
    let t = tokens(layout::dark());
    let row = rune::row()
        .key("history-search-row")
        .w_full()
        .min_w(0.0)
        .min_h(52.0)
        .px(t.space(Space::Md).px())
        .py(10.0)
        .center_y()
        .gap(t.space(Space::Sm).px())
        .fill(t.color("surface-field"))
        .child(
            rune::icon(
                &crate::shell::icons::SEARCH,
                t.length(crate::Length::Icon).px(),
            )
            .color(t.color("text-muted"))
            .a11y_hidden(),
        )
        .children(children);
    if has_body {
        row.border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
            .border_layout()
    } else {
        row
    }
}

pub fn clear_button<S: 'static>(
    label: &str,
    press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> El {
    crate::icon_button::IconButton::action(&crate::window_control::CLOSE, label)
        .control_size(rune_kit::ControlSize::Small)
        .activate_on_space(false)
        .on_press_tx(press)
        .build()
}

pub fn status_banner(key: &str, text: &str, top_border: bool) -> El {
    let t = tokens(layout::dark());
    let row = rune::row()
        .w_full()
        .px(t.space(Space::Md).px())
        .py(t.space(Space::Sm).px())
        .center()
        .child(
            rune::text(text)
                .key(key)
                .role("status")
                .text_role(crate::TextRole::Small)
                .color(t.color("text-muted"))
                .wrap(),
        );
    if top_border {
        row.border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
    } else {
        row
    }
}

pub fn count_label(text: impl Into<String>) -> El {
    let t = tokens(layout::dark());
    rune::text(text.into())
        .role("status")
        .text_role(crate::TextRole::Small)
        .color(t.color("text-muted"))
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
            .items_start()
            .child(panel);
    }
    let width = (w - 2.0 * inset).min(POPOVER_MAX_WIDTH);
    let available = h - 2.0 * inset;
    // Anchor the search popover to the left edge of the transcript instead of centering it.
    let [x, y] = position.unwrap_or([left + inset, top + inset]);
    panel
        .w(width)
        .max_h(available)
        .pin(
            Some((x - left).clamp(inset, (w - width - inset).max(inset))),
            Some((y - top).clamp(inset, (h - height.min(available) - inset).max(inset))),
            None,
            None,
        )
        .unmirrored()
}

pub fn close<S: 'static>(label: &str, action: impl Fn(&mut S, &mut rune::Tx) + 'static) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let (w, h) = if layout::touch_controls() {
        let side = t.length(crate::Length::TouchTarget).px();
        (side, side)
    } else {
        (
            t.metric("windowIcon", "width").px(),
            t.metric("windowIcon", "height").px(),
        )
    };
    crate::icon_button::IconButton::action(&crate::window_control::CLOSE, label)
        .no_help()
        .dimensions(w, h)
        .radius(t.metric("windowIcon", "borderRadius").px())
        .icon_size(t.metric("windowIconGlyph", "width").px())
        .on_press_tx(action)
        .build_for(dark)
}

pub fn scope_picker(key: &str, options: &[&str], label: String) -> rune_kit::Select {
    rune_kit::Select::new(key, options)
        .label(label)
        .appearance(rune_kit::SelectAppearance::Field)
        .width(184.0)
        .step_closed(true)
}

pub fn build_scope(picker: rune_kit::Select, layer: &mut Vec<El>) -> El {
    crate::settings::build_picker(picker, layer).shrink()
}

pub fn technical<S: 'static>(checked: bool, label: &str, action: impl Fn(&mut S) + 'static) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = crate::kit(dark);
    let (box_fill, box_border) = if checked {
        (t.color("accent-primary"), t.color("accent-primary"))
    } else {
        (t.color("surface-control"), t.color("border-strong"))
    };
    let indicator = rune::el()
        .size(14.0, 14.0)
        .center()
        .radius(0.0)
        .fill(box_fill)
        .border(1.0, box_border)
        .border_layout()
        .child(
            rune::icon(k.glyph.check, 10.0)
                .color(t.color("text-on-accent"))
                .opacity(if checked { 1.0 } else { 0.0 }),
        )
        .a11y_hidden();
    let toggle = std::rc::Rc::new(action);
    let key_toggle = toggle.clone();
    rune::row()
        .role("checkbox")
        .checked(checked)
        .label(label)
        .focusable(true)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xxs).px())
        .px(t.space(Space::Xxs).px())
        .hover(t.color("surface-hover-overlay"))
        .focus_ring(1.0, -1.0, k.c.border_focus)
        .child(indicator)
        .child(
            rune::text(label)
                .font(rune::TextStyle::new(14.0, t.number("font-weight-regular").px()).lh(20.0))
                .color(t.color("text-primary"))
                .a11y_hidden(),
        )
        .on_press(move |s: &mut S| toggle(s))
        .on_key(move |s: &mut S, key, tx| {
            let activate =
                key.key == rune::Key::Enter || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
            if !activate || key.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat() {
                key_toggle(s);
            }
            true
        })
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
    crate::icon_button::IconButton::toggle(&crate::shell::icons::SEARCH, label, open)
        .toggle_aria(crate::icon_button::ToggleAria::Expanded)
        .control_size(rune_kit::ControlSize::Regular)
        .on_press_tx(press)
        .build()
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
    rune::col()
        .w_full()
        .min_w(0.0)
        .shrink()
        .max_h(RESULTS_MAX_HEIGHT)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}

pub fn preview_blocks() -> El {
    rune::col()
        .w_full()
        .min_w(0.0)
        .shrink()
        .max_h(PREVIEW_MAX_HEIGHT)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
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

#[cfg(test)]
#[test]
fn normalize_excerpt_collapses_newlines_tabs_and_extra_spaces() {
    assert_eq!(
        normalize_excerpt("  first line\r\n\tsecond   line\n  terminal\u{00a0}: hit  "),
        "first line second line terminal\u{00a0}: hit"
    );
    assert_eq!(normalize_excerpt("   \n\t  "), "");
}

#[cfg(test)]
#[test]
fn literal_query_highlights_phrase_on_normalized_excerpt() {
    let normalized = normalize_excerpt("Open the\n  Terminal\tpanel now");
    let phrase = vec!["terminal".to_string()];
    let query = Query {
        terms: &phrase,
        ranked: false,
        active: false,
        claimed: None,
    };
    let found: Vec<&str> = query
        .ranges(&normalized, 8)
        .into_iter()
        .map(|r| &normalized[r])
        .collect();
    assert_eq!(found, ["Terminal"]);
}

#[cfg(test)]
#[test]
fn ba43_history_search_uses_14px_white_checkbox_borderless_input_and_two_rows() {
    let mut rt =
        rune::Runtime::new(
            rune::edit::TextEdit::new(""),
            |edit, _| {
                layout::with_appearance(true, || {
                    rune::col()
                        .w(600.0)
                        .child(toolbar_row([technical(
                            false,
                            "Include technical",
                            |_: &mut rune::edit::TextEdit| {},
                        )
                        .key("cb")]))
                        .child(search_row(
                            [build_query(crate::layout::hinted_field(edit, "Search..."))
                                .key("query")],
                            false,
                        ))
                })
            },
            (640.0, 200.0),
            rune::Env::new(true, 1.0),
        );
    rt.frame(0.0);
    let elements = rt.elements();
    let t = tokens(true);

    let toolbar = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("history-search-toolbar"))
        .expect("toolbar");
    let row_el = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("history-search-row"))
        .expect("search row");
    assert!(
        (98.0..=116.0).contains(&(toolbar.rect[3] + row_el.rect[3])),
        "two-row height must be ~100-110px, got {}",
        toolbar.rect[3] + row_el.rect[3]
    );
    assert_eq!(row_el.fill, t.color("surface-field"));

    let cb = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("cb"))
        .expect("checkbox");
    let cb_prefix = format!("{}/", cb.path);
    let cb_label = elements
        .iter()
        .find(|el| {
            el.path.starts_with(&cb_prefix) && el.text.as_deref() == Some("Include technical")
        })
        .expect("checkbox label");
    assert_eq!(cb_label.text_style.as_ref().map(|f| f.size), Some(14.0));
    assert_eq!(cb_label.text_color, Some(t.color("text-primary")));

    let query = elements
        .iter()
        .find(|el| el.key.as_deref() == Some("query"))
        .expect("query input");
    assert_eq!(query.border_color, None);
    assert_eq!(query.fill.a, 0.0);
}

#[cfg(test)]
#[test]
fn floating_history_search_drags_physically_right_in_rtl_without_teleportation() {
    #[derive(Default)]
    struct DragState {
        position: Option<[f32; 2]>,
        drag: Option<([f32; 2], Option<[f32; 2]>)>,
        frame: std::rc::Rc<std::cell::Cell<[f32; 4]>>,
    }

    let mut rt = rune::Runtime::new(
        DragState::default(),
        |s, cx| {
            let host = cx.window_layout("history-search-host").unwrap_or_default();
            let height = cx
                .layout_with("history-search", |rect| rect[3])
                .unwrap_or_default();
            let frame = s.frame.clone();
            layout::with_appearance(true, || {
                let handle = drag_handle(|s: &mut DragState, gesture, tx| match gesture {
                    WindowDrag::Start => {
                        let [x, y, _, _] = s.frame.get();
                        s.drag = Some(([x, y], s.position));
                    }
                    WindowDrag::Move([dx, dy]) => {
                        if let Some(([x, y], _)) = s.drag {
                            s.position = Some([x + dx, y + dy]);
                            tx.instant();
                        }
                    }
                    WindowDrag::End(at) => {
                        if let Some(([x, y], original)) = s.drag.take() {
                            s.position = at.map(|[dx, dy]| [x + dx, y + dy]).or(original);
                            tx.instant();
                        }
                    }
                })
                .key("history-search-drag");
                let search_panel = panel()
                    .key("history-search")
                    .on_layout(move |_: &mut DragState, rect| frame.set(rect))
                    .child(toolbar_row([handle]));
                let overlay = floating(search_panel, s.position, host, height);
                let host_box = layout::with_overlays(
                    rune::el().key("history-search-host").w(760.0).h(360.0),
                    vec![overlay],
                );
                rune::col()
                    .w(800.0)
                    .h(400.0)
                    .pl(24.0)
                    .pt(20.0)
                    .dir(rune::Direction::Rtl)
                    .child(host_box)
            })
        },
        (800.0, 400.0),
        rune::Env::new(true, 1.0),
    );
    rt.frame(0.016);
    rt.frame(0.016);
    rt.frame(0.016);

    let panel_rect = |rt: &rune::Runtime<DragState>| {
        rt.elements()
            .into_iter()
            .find(|el| el.key.as_deref() == Some("history-search"))
            .expect("history search panel")
            .visible
    };
    let before = panel_rect(&rt);

    let (hx, hy) = rt.find("history-search-drag").expect("drag handle");
    rt.pointer_down(hx, hy);
    rt.frame(0.016);
    let on_down = panel_rect(&rt);
    assert!(
        (on_down[0] - before[0]).abs() <= 0.5 && (on_down[1] - before[1]).abs() <= 0.5,
        "pointer_down in RTL must not teleport history search: before={before:?} on_down={on_down:?}"
    );

    rt.pointer_move(hx + 30.0, hy + 20.0);
    rt.frame(0.016);
    rt.pointer_up(hx + 30.0, hy + 20.0);
    rt.frame(0.016);
    let after = panel_rect(&rt);
    assert!(
        (after[0] - (before[0] + 30.0)).abs() <= 1.5
            && (after[1] - (before[1] + 20.0)).abs() <= 1.5,
        "RTL drag right (+dx) must move history search physically right: before={before:?} after={after:?}"
    );
}
