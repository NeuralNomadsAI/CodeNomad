//! Shared token and cost chips for the transcript and Status.
pub mod numbers;
use crate::{
    Length, Space, TextRole, Tokens,
    layout::{self, Layout},
    tokens,
};
use rune::{El, Span, SpanBox, rich, row, text};
use std::rc::Rc;

const CHIP_HEIGHT: f32 = 22.0;
const CHEVRON_SIZE: f32 = 12.0;

fn chip_height(_theme: &Tokens) -> f32 {
    CHIP_HEIGHT
}

#[derive(Clone, Copy, Debug)]
pub struct Metric<'a> {
    pub label: &'a str,
    pub value: &'a str,
    pub full: &'a str,
}

pub fn metric(label: &str, value: &str, full: &str) -> El {
    crate::chip::metric(label, value, full)
}

/// Secondary status note inside the Tokens thread-totals block (e.g. partial or unavailable totals).
pub fn status_note(message: &str) -> El {
    let t = tokens(layout::dark());
    text(message)
        .text_role(TextRole::Small)
        .color(t.color("text-secondary"))
        .wrap()
        .shrink()
        .min_w(0.0)
        .role("status")
}

fn metrics_caption(items: &[Metric<'_>]) -> String {
    let mut caption = String::new();
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            caption.push_str(", ");
        }
        caption.push_str(item.label);
        caption.push_str(": ");
        caption.push_str(item.full);
    }
    caption
}

fn summary_strip(key: &str, items: &[Metric<'_>], theme: &Tokens) -> El {
    let mut line = String::new();
    let mut spans = Vec::with_capacity(items.len());
    let mut boxes = Vec::with_capacity(items.len());
    let value_ink = theme.color("text-primary");
    let chip_box = SpanBox::new()
        .border(theme.color("border-base"), 1.0)
        .radius(theme.length(Length::ChipRadius).px());
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            line.push(' ');
        }
        let start = line.len();
        line.push('\u{00a0}');
        if !item.label.is_empty() {
            line.push_str(item.label);
            line.push('\u{00a0}');
        }
        let value_start = line.len();
        line.push_str(item.value);
        let value_end = line.len();
        line.push('\u{00a0}');
        let end = line.len();
        spans.push(Span::new(value_start, value_end).color(value_ink));
        boxes.push((start..end, chip_box));
    }
    let summary_font =
        rune::TextStyle::new(10.0, theme.number("font-weight-regular").px()).lh(14.0);
    rich(line, spans)
        .font(summary_font)
        .color(theme.color("text-muted"))
        .span_boxes(boxes)
        .truncate()
        .remaining()
        .shrink()
        .min_w(0.0)
        .py(theme.space(Space::Xxs).px())
        .help(metrics_caption(items))
        .key(format!("summary-{key}"))
}

pub fn disclosure<S: 'static>(
    key: &str,
    label: &str,
    heading: Option<&str>,
    expanded: bool,
    items: &[Metric<'_>],
    press: impl Fn(&mut S) + 'static,
) -> El {
    let theme = tokens(layout::dark());
    let gap = theme.space(Space::Xs).px();
    let chip_h = chip_height(theme);
    let focus_width = theme.metric("windowIconFocus", "outlineWidth").px();
    let chevron_icon =
        crate::disclosure::chevron_rtl(expanded, CHEVRON_SIZE).color(theme.color("text-muted"));
    let chevron = row()
        .w(16.0)
        .h(chip_h)
        .center()
        .child(chevron_icon)
        .key(format!("chevron-{key}"))
        .a11y_hidden();

    let action = Rc::new(move |s: &mut S, _: &mut rune::Tx| press(s));
    let on_press = action.clone();
    let mut trigger = row()
        .full_width()
        .min_w(0.0)
        .gap(gap)
        .hover(theme.color("surface-hover"))
        .focus_ring(focus_width, -focus_width, theme.color("focus-ring-color"))
        .role("button")
        .label(label)
        .help(metrics_caption(items))
        .expanded(expanded)
        .focusable(true)
        .on_press(move |s: &mut S, tx: &mut rune::Tx| on_press(s, tx))
        .on_key(layout::enter_action(action))
        .key(format!("toggle-{key}"));

    let make_head = |heading: &str, chevron: El| {
        row()
            .key("head")
            .min_h(chip_h)
            .items_center()
            .gap(gap)
            .child(chevron)
            .child(
                text(heading)
                    .text_role(TextRole::Label)
                    .color(theme.color("text-muted"))
                    .a11y_hidden(),
            )
            .a11y_hidden()
    };

    if !expanded {
        trigger = trigger.min_h(chip_h).items_center();
        if let Some(heading) = heading {
            trigger = trigger.child(make_head(heading, chevron));
        } else {
            trigger = trigger.child(chevron);
        }
        trigger = trigger.child(summary_strip(key, items, theme).a11y_hidden());
    } else if let Some(heading) = heading {
        trigger = trigger
            .flex_wrap()
            .items_center()
            .child(make_head(heading, chevron))
            .children(items.iter().enumerate().map(|(i, item)| {
                metric(item.label, item.value, item.full)
                    .key(format!("chip-{key}-{i}"))
                    .a11y_hidden()
            }));
    } else {
        let chips = row()
            .remaining()
            .min_w(0.0)
            .flex_wrap()
            .items_center()
            .gap(gap)
            .children(items.iter().enumerate().map(|(i, item)| {
                metric(item.label, item.value, item.full)
                    .key(format!("chip-{key}-{i}"))
                    .a11y_hidden()
            }));
        trigger = trigger.items_start().child(chevron).child(chips);
    }

    row().full_width().min_w(0.0).child(trigger).key(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Key, KeyEvent, Mods, Runtime};

    #[derive(Default)]
    struct Harness {
        expanded: bool,
    }

    fn view(s: &Harness, _: &mut rune::Cx<Harness>) -> El {
        let summary = [
            Metric {
                label: "Input",
                value: "1.2M",
                full: "1,234,567",
            },
            Metric {
                label: "Output",
                value: "23K",
                full: "23,456",
            },
            Metric {
                label: "Cost",
                value: "$12.34",
                full: "$12.34",
            },
        ];
        let full = [
            Metric {
                label: "Input",
                value: "1.2M",
                full: "1,234,567",
            },
            Metric {
                label: "Output",
                value: "23K",
                full: "23,456",
            },
            Metric {
                label: "Reasoning",
                value: "500",
                full: "500",
            },
            Metric {
                label: "Cache Read",
                value: "2K",
                full: "2,400",
            },
            Metric {
                label: "Cache Write",
                value: "48",
                full: "48",
            },
            Metric {
                label: "Cost",
                value: "$12.34",
                full: "$12.34",
            },
        ];
        let items: &[Metric<'_>] = if s.expanded { &full } else { &summary };
        let body = disclosure(
            "row",
            "Expand token metrics. Input: 1,234,567",
            None,
            s.expanded,
            items,
            |s: &mut Harness| s.expanded = !s.expanded,
        );
        rune::col().w_full().child(body)
    }

    #[test]
    fn disclosure_toggles_by_enter_and_space() {
        let mut rt = Runtime::new(
            Harness::default(),
            view,
            (220.0, 200.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        rt.update(|_, tx| tx.focus("toggle-row", true));
        rt.frame(0.0);

        let enter = KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        };
        rt.key(enter.clone());
        rt.key_up(enter);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.expanded, "Enter must expand disclosure");

        let space = KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        };
        rt.key(space.clone());
        rt.key_up(space);
        rt.frame(1.0 / 60.0);
        assert!(!rt.state.expanded, "Space must collapse disclosure");
    }
}
