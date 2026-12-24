//! Conversation header indicators (context usage meter and connection indicator).
use crate::{
    Length, Space, TextRole, layout,
    primitives::{TxAction, enter_or_space_action},
    status_dot::ServiceDot,
    tokens,
};
use rune::{Cursor, El, HasPopup, Icon, Tx, el, icon, row, text};
use std::rc::Rc;

pub const CONTEXT_METER_KEY: &str = "context-meter";

const DIAL_SIZE: f32 = 22.0;
const DIAL_DIAMETER: f32 = 18.0;
const DIAL_RADIUS: f32 = 9.0;
const METER_LABEL_SIZE: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContextMeterDensity {
    Full,
    Compact,
    DialOnly,
}

static SECTOR_FULL: Icon = Icon {
    name: "context-sector-36",
    view: 22.0,
    body: r#"<circle cx="11" cy="11" r="9" fill="currentColor"/>"#,
};

static SECTORS: [Icon; 35] = [
    Icon {
        name: "context-sector-01",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 12.56 2.14 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-02",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 14.08 2.54 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-03",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 15.5 3.21 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-04",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 16.79 4.11 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-05",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 17.89 5.21 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-06",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 18.79 6.5 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-07",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 19.46 7.92 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-08",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 19.86 9.44 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-09",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 20 11 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-10",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 19.86 12.56 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-11",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 19.46 14.08 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-12",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 18.79 15.5 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-13",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 17.89 16.79 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-14",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 16.79 17.89 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-15",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 15.5 18.79 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-16",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 14.08 19.46 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-17",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 12.56 19.86 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-18",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 0 1 11 20 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-19",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 9.44 19.86 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-20",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 7.92 19.46 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-21",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 6.5 18.79 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-22",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 5.21 17.89 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-23",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 4.11 16.79 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-24",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 3.21 15.5 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-25",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 2.54 14.08 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-26",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 2.14 12.56 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-27",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 2 11 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-28",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 2.14 9.44 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-29",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 2.54 7.92 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-30",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 3.21 6.5 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-31",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 4.11 5.21 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-32",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 5.21 4.11 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-33",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 6.5 3.21 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-34",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 7.92 2.54 Z" fill="currentColor"/>"#,
    },
    Icon {
        name: "context-sector-35",
        view: 22.0,
        body: r#"<path d="M 11 11 L 11 2 A 9 9 0 1 1 9.44 2.14 Z" fill="currentColor"/>"#,
    },
];

fn sector_icon(ratio: f32) -> Option<&'static Icon> {
    if ratio <= 0.001 {
        return None;
    }
    if ratio >= 0.999 {
        return Some(&SECTOR_FULL);
    }
    let step = ((ratio.clamp(0.0, 1.0) * 36.0).round() as usize).clamp(1, 35);
    Some(&SECTORS[step - 1])
}

fn context_meter_parts(
    used_label: &str,
    used_value: &str,
    available_label: &str,
    available_value: &str,
    ratio: Option<f32>,
    density: ContextMeterDensity,
) -> (El, Option<El>, f32) {
    let t = tokens(layout::dark());
    let sector = ratio.and_then(|value| {
        let glyph = sector_icon(value)?;
        let color = if value >= 0.8 {
            t.color("status-error")
        } else if value >= 0.6 {
            t.color("status-warning")
        } else {
            t.color("status-success")
        };
        Some(
            icon(glyph, DIAL_SIZE)
                .key("context-meter-sector")
                .color(color)
                .opacity(0.95)
                .pin(Some(0.0), Some(0.0), None, None)
                .a11y_hidden(),
        )
    });
    let dial = row()
        .key("context-meter-dot")
        .size(DIAL_SIZE, DIAL_SIZE)
        .center()
        .a11y_hidden()
        .child(
            el().size(DIAL_DIAMETER, DIAL_DIAMETER)
                .radius(DIAL_RADIUS)
                .fill(t.color("surface-secondary"))
                .border(1.0, t.color("border-base"))
                .border_layout()
                .a11y_hidden(),
        )
        .children(sector);

    let values = (density != ContextMeterDensity::DialOnly).then(|| {
        let label_font =
            rune::TextStyle::new(METER_LABEL_SIZE, t.number("font-weight-regular").px());
        let value_font = rune::TextStyle::new(
            t.text(TextRole::Small).size,
            t.number("font-weight-semibold").px(),
        );
        let muted = t.color("text-muted");
        let primary = t.color("text-primary");
        let show_labels = density == ContextMeterDensity::Full;
        let used_upper = show_labels.then(|| used_label.to_uppercase());
        let avail_upper = show_labels.then(|| available_label.to_uppercase());
        row()
            .key("context-meter-values")
            .center_y()
            .gap(t.space(Space::Sm).px())
            .px(t.space(Space::Sm).px())
            .py(t.space(Space::Xxs).px())
            .radius(t.length(Length::ChipRadius).px())
            .border(1.0, t.color("border-base"))
            .border_layout()
            .opacity(0.5)
            .a11y_hidden()
            .children(used_upper.map(|label| {
                text(label)
                    .key("context-meter-used-label")
                    .font(label_font)
                    .color(muted)
                    .a11y_hidden()
            }))
            .child(
                text(used_value)
                    .font(value_font)
                    .color(primary)
                    .a11y_hidden(),
            )
            .child(
                text("/")
                    .font(t.text(TextRole::Small))
                    .color(muted)
                    .a11y_hidden(),
            )
            .children(avail_upper.map(|label| {
                text(label)
                    .key("context-meter-avail-label")
                    .font(label_font)
                    .color(muted)
                    .a11y_hidden()
            }))
            .child(
                text(available_value)
                    .font(value_font)
                    .color(primary)
                    .a11y_hidden(),
            )
    });

    let gap = if density == ContextMeterDensity::DialOnly {
        0.0
    } else {
        t.space(Space::Sm).px()
    };
    (dial, values, gap)
}

pub fn context_meter(
    used_label: &str,
    used_value: &str,
    available_label: &str,
    available_value: &str,
    ratio: Option<f32>,
    density: ContextMeterDensity,
    tooltip: &str,
) -> El {
    let (dial, values, gap) = context_meter_parts(
        used_label,
        used_value,
        available_label,
        available_value,
        ratio,
        density,
    );
    row()
        .key(CONTEXT_METER_KEY)
        .center_y()
        .gap(gap)
        .label(tooltip)
        .help(tooltip)
        .child(dial)
        .children(values)
}

#[allow(clippy::too_many_arguments)]
pub fn context_meter_button<S: 'static>(
    used_label: &str,
    used_value: &str,
    available_label: &str,
    available_value: &str,
    ratio: Option<f32>,
    density: ContextMeterDensity,
    tooltip: &str,
    action_label: &str,
    open: bool,
    touch: bool,
    on_press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (dial, values, gap) = context_meter_parts(
        used_label,
        used_value,
        available_label,
        available_value,
        ratio,
        density,
    );
    let press: TxAction<S> = Rc::new(on_press);
    let click = press.clone();
    let mut trigger = row()
        .key(CONTEXT_METER_KEY)
        .center_y()
        .gap(gap)
        .role("button")
        .label(format!("{action_label}: {tooltip}"))
        .help(tooltip)
        .has_popup(HasPopup::Dialog)
        .expanded(open)
        .controls(super::super::context_inspector::DIALOG_KEY)
        .cursor(Cursor::Pointer)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            t.metric("windowIconFocus", "outlineOffset").px(),
            t.color("focus-ring-color"),
        )
        .child(dial)
        .children(values)
        .on_press(move |s: &mut S, tx: &mut Tx| click(s, tx))
        .on_key(enter_or_space_action(press));
    if touch {
        let side = t.length(Length::TouchTarget).px();
        trigger = trigger.min_w(side).min_h(side).justify_center();
    }
    trigger
}

pub fn connection_indicator(state: ServiceDot, label: &str, show_label: bool) -> El {
    let t = tokens(layout::dark());
    let dot = crate::status_dot::StatusDot::connection(state)
        .key("connection-status-dot")
        .build();
    row()
        .key("connection-status")
        // The label gives way, never the dot.
        .shrink()
        .min_w(t.space(Space::Sm).px())
        .center_y()
        .gap(t.space(Space::Xs).px() + t.space(Space::Xxs).px())
        .role("img")
        .label(label)
        .help(label)
        .child(dot)
        .children(show_label.then(|| {
            text(label)
                .font(t.text(TextRole::Small))
                .color(t.color("text-muted"))
                .truncate()
                .shrink()
                .min_w(0.0)
                .a11y_hidden()
        }))
}
