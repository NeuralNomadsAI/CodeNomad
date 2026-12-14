//! Completed question receipts, matching `messaging/tool-call/question.css`.
use crate::{Space, TextRole, layout, layout::dark, tokens};
use rune::{Cursor, El, Tx, col, row, text};
use std::rc::Rc;

pub fn receipt(items: Vec<El>) -> El {
    let t = tokens(dark());
    col()
        .w_full()
        .padding(t.space(Space::Md).px())
        .gap(t.space(Space::Md).px())
        .children(items)
}

pub fn item(
    header: Option<&str>,
    prompt: &str,
    answer_caption: &str,
    answer: El,
    choices: Option<El>,
    separated: bool,
) -> El {
    let t = tokens(dark());
    let mut prompt_font = t.text(TextRole::UiSmall);
    prompt_font.weight = t.number("font-weight-semibold").px();
    let mut item = col().w_full().gap(t.space(Space::Sm).px());
    if separated {
        item = item
            .pt(t.space(Space::Md).px())
            .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
            .border_layout();
    }
    item.child(
        col()
            .gap(t.space(Space::Xxs).px())
            .children(header.map(caption))
            .child(literal(text(prompt).font(prompt_font))),
    )
    .child(
        col()
            .gap(t.space(Space::Xxs).px())
            .child(caption(answer_caption))
            .child(answer),
    )
    .children(choices)
}

pub fn selected_answers(answers: Vec<El>) -> El {
    let t = tokens(dark());
    // Rune mirrors padding and borders with the inherited direction (`left` is inline-start).
    list(answers)
        .pl(t.space(Space::Sm).px())
        .border_sides([0.0, 0.0, 0.0, 2.0], t.color("accent-primary"))
        .border_layout()
}

pub fn missing_answer(label: &str) -> El {
    let t = tokens(dark());
    text(label)
        .font(t.text(TextRole::UiSmall))
        .color(t.color("text-secondary"))
        .wrap_anywhere()
}

pub fn option(label: El, description: Option<&str>) -> El {
    col()
        .w_full()
        .role("listitem")
        .gap(tokens(dark()).space(Space::Xxs).px())
        .child(label)
        .children(description.map(caption))
}

pub fn option_label(label: &str, selected: bool) -> El {
    let t = tokens(dark());
    let mut font = t.text(if selected {
        TextRole::UiSmall
    } else {
        TextRole::Small
    });
    font.weight = t.number("font-weight-medium").px();
    literal(text(label).font(font))
}

pub fn choices<S: 'static>(
    key: String,
    label: &str,
    options: Option<Vec<El>>,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let t = tokens(dark());
    let font = t.text(TextRole::Small);
    let open = options.is_some();
    let accent = t.color("accent-primary");
    let resting = t.color("text-secondary");
    let hovered = t.color("text-primary");
    let marker = crate::disclosure::chevron_rtl(open, font.size)
        .color(resting)
        .group_color(hovered);
    let action = Rc::new(move |s: &mut S, _: &mut Tx| toggle(s));
    let pointer = action.clone();
    let summary = row()
        .key(key)
        .self_start()
        .min_w(0.0)
        .center_y()
        .gap(font.size * 0.4)
        .py(t.space(Space::Xxs).px())
        .hover_group()
        .cursor(Cursor::Pointer)
        .focus_ring(2.0, 2.0, accent)
        .focus_ring_radius(0.0)
        .role("button")
        .label(label)
        .expanded(open)
        .focusable(true)
        .on_press(move |s: &mut S, tx: &mut rune::Tx| pointer(s, tx))
        .on_key(layout::enter_action(action))
        .child(marker.a11y_hidden())
        .child(
            text(label)
                .font(font)
                .color(resting)
                .group_color(hovered)
                .wrap()
                .shrink()
                .min_w(0.0)
                .a11y_hidden(),
        );
    col()
        .w_full()
        .gap(t.space(Space::Xs).px())
        .child(summary)
        .children(options.map(list))
}

fn list(items: Vec<El>) -> El {
    col()
        .w_full()
        .role("list")
        .gap(tokens(dark()).space(Space::Sm).px())
        .children(items)
}

fn caption(value: &str) -> El {
    let t = tokens(dark());
    literal(
        text(value)
            .font(t.text(TextRole::Small))
            .color(t.color("text-secondary")),
    )
}

fn literal(line: El) -> El {
    line.wrap_anywhere().selectable(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::Layout;
    use rune::{Cx, Env, Key, KeyEvent, Mods, Runtime};

    fn key<S: 'static>(rt: &mut Runtime<S>, key: Key) {
        let event = KeyEvent {
            key,
            mods: Mods::default(),
        };
        rt.key(event.clone());
        rt.key_up(event);
        rt.frame(0.0);
    }

    #[test]
    fn summary_fits_its_label_at_inline_start_and_toggles_with_mouse_and_keyboard() {
        for locale in ["en", "he"] {
            for width in [360.0, 960.0] {
                let mut rt = Runtime::new(
                    (false, locale),
                    |&(open, locale), cx: &mut Cx<(bool, &str)>| {
                        cx.web_focus();
                        choices(
                            "summary".into(),
                            if locale == "he" {
                                "אפשרויות אחרות (1)"
                            } else {
                                "Other choices (1)"
                            },
                            open.then(|| vec![option(option_label("Pear", false), None)]),
                            |state: &mut (bool, &str)| state.0 = !state.0,
                        )
                        .key("choices")
                        .locale_direction(locale)
                    },
                    (width, 160.0),
                    Env::new(false, 1.0),
                );
                rt.set_full_keyboard_access(false);
                rt.frame(0.0);
                let elements = rt.elements();
                let summary = elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some("summary"))
                    .unwrap();
                let choices = elements
                    .iter()
                    .find(|e| e.key.as_deref() == Some("choices"))
                    .unwrap();
                let [_, y, _, h] = summary.rect;
                let [left, _, full_w, _] = choices.rect;
                assert_eq!(summary.expanded, Some(false));
                let outside = if locale == "he" {
                    left + 10.0
                } else {
                    left + full_w - 10.0
                };
                rt.pointer_down(outside, y + h / 2.0);
                rt.pointer_up(outside, y + h / 2.0);
                rt.frame(0.0);
                assert!(!rt.state.0, "blank space is not part of the summary");
                key(&mut rt, Key::Tab);
                assert!(
                    rt.elements()
                        .iter()
                        .any(|e| e.key.as_deref() == Some("summary") && e.focus_visible)
                );
                key(&mut rt, Key::Enter);
                assert!(rt.state.0, "Enter opens");
                key(&mut rt, Key::Text(" ".into()));
                assert!(!rt.state.0, "Space closes");
                let (x, y) = rt.find("summary").unwrap();
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.0);
                assert!(rt.state.0, "click opens");
                let opened = rt
                    .elements()
                    .into_iter()
                    .find(|e| e.key.as_deref() == Some("summary"))
                    .unwrap();
                assert_eq!(opened.expanded, Some(true));
                assert!(opened.focused);
                assert!(rt.accessibility_json().to_string().contains("Pear"));
                let (x, y) = rt.find("summary").unwrap();
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.0);
                assert!(!rt.state.0, "second click closes");
                assert!(!rt.accessibility_json().to_string().contains("Pear"));
            }
        }
    }
}
