//! Shared field and inline-bar trigger chrome for CodeNomad selects, comboboxes, and pickers.

use super::overlay::DISABLED_TRIGGER_OPACITY;
use crate::{
    Space, disclosure, kit,
    layout::{self, Layout},
    tokens,
};
use rune::{El, HasPopup, KeyEvent, Spring, TextStyle, Tx, el, row, text};

pub(crate) struct FieldTriggerChrome<'a> {
    pub dark: bool,
    pub key: String,
    pub label: &'a str,
    pub display: &'a str,
    pub current: Option<&'a str>,
    pub controls: Option<String>,
    pub leading: Option<El>,
    pub width: f32,
    pub height: f32,
    pub fill: bool,
    pub grow: Option<f32>,
    pub centered: bool,
    pub font: TextStyle,
    pub value_role: &'static str,
    pub open: bool,
    pub disabled: bool,
    pub disabled_reason: Option<&'a str>,
    pub help: Option<&'a str>,
    pub description: Option<&'a str>,
}

pub(crate) struct TriggerAria<'a> {
    pub key: String,
    pub label: &'a str,
    pub current: Option<&'a str>,
    pub controls: Option<String>,
    pub open: bool,
    pub disabled: bool,
    pub disabled_reason: Option<&'a str>,
    pub help: Option<&'a str>,
    pub description: Option<&'a str>,
}

/// Wires WAI-ARIA combobox trigger semantics onto any trigger visual via
/// `rune_kit::headless::Select::build_trigger`, preserving custom keys, `disabled_reason`
/// focusability (`aria-disabled` + tooltip/description), and `Return` activation.
pub(crate) fn wire_trigger_aria(visual: El, spec: TriggerAria<'_>) -> El {
    let open = spec.open && !spec.disabled;
    let reachable_disabled = spec.disabled && spec.disabled_reason.is_some();
    let mut trigger = rune_kit::headless::Select::new(spec.key.trim_end_matches("-trigger"))
        .trigger(visual)
        .label(spec.label)
        .current_label(spec.current)
        .disabled(spec.disabled && !reachable_disabled)
        .open(open)
        .has_popup(false)
        .build_trigger()
        .key(spec.key)
        .has_popup(HasPopup::Listbox)
        .aria_disabled(spec.disabled);
    if !spec.disabled {
        trigger = trigger.press_on_return();
    }
    if let Some(controls) = spec.controls {
        trigger = trigger.controls(controls);
    }
    if spec.disabled
        && let Some(reason) = spec.disabled_reason
    {
        trigger = trigger.description(reason).help(reason);
    } else {
        if let Some(help) = spec.help {
            trigger = trigger.help(help);
        }
        if let Some(description) = spec.description {
            trigger = trigger.description(description);
        }
    }
    trigger
}

/// Shared field trigger visual & accessibility shell (`surface-control`, 1px inset `border-base`
/// ring, optional leading icon, truncated label, rotating `disclosure::selector_chevron`).
pub(crate) fn field_trigger_el(spec: FieldTriggerChrome<'_>) -> El {
    let dark = spec.dark;
    let t = tokens(dark);
    let k = kit(dark);
    let open = spec.open && !spec.disabled;
    let muted = spec.current.is_none() || spec.disabled;
    let value_ink = if muted {
        t.color("text-muted")
    } else {
        t.color(spec.value_role)
    };
    let size = k
        .metrics
        .select
        .unwrap_or_else(|| rune_kit::SelectMetrics::kit(&k));

    let visual = row()
        .h(spec.height)
        .pl(if spec.centered && spec.leading.is_none() {
            10.0
        } else {
            8.0
        })
        .pr(6.0)
        .gap(6.0)
        .center_y()
        .radius(k.radius.md)
        .fill(t.color("surface-control"))
        .motion(Spring::NONE);

    let mut trigger = wire_trigger_aria(
        visual,
        TriggerAria {
            key: spec.key,
            label: spec.label,
            current: spec.current,
            controls: spec.controls,
            open,
            disabled: spec.disabled,
            disabled_reason: spec.disabled_reason,
            help: spec.help,
            description: spec.description,
        },
    );

    trigger = if let Some(grow) = spec.grow {
        trigger.grow(grow).shrink().min_w(0.0)
    } else if spec.fill {
        trigger.full_width().shrink().min_w(0.0)
    } else {
        trigger.w(spec.width).max_w(spec.width).shrink().min_w(0.0)
    };

    let has_leading = spec.leading.is_some();
    if let Some(leading) = spec.leading {
        trigger = trigger.child(leading);
    }

    let value_label = text(spec.display)
        .font(spec.font)
        .color(value_ink)
        .truncate();
    if spec.centered {
        if !has_leading {
            trigger = trigger.child(el().w(size.chevron_box).a11y_hidden());
        }
        trigger = trigger.child(
            el().grow(1.0)
                .shrink()
                .min_w(0.0)
                .center()
                .a11y_hidden()
                .child(value_label),
        );
    } else {
        trigger = trigger.child(
            el().grow(1.0)
                .shrink()
                .min_w(0.0)
                .a11y_hidden()
                .child(value_label),
        );
    }

    trigger = trigger.child(
        el().size(size.chevron_box, size.chevron_box)
            .center()
            .a11y_hidden()
            .child(disclosure::selector_chevron(open, 12.0).color(t.color("text-muted"))),
    );

    let trigger = k.elevate(trigger, k.elevation.input());
    if spec.disabled {
        trigger
            .opacity(DISABLED_TRIGGER_OPACITY)
            .focus_ring(2.0, 2.0, k.c.border_focus)
    } else if open {
        trigger.no_focus_ring()
    } else {
        k.apply_hover_motion(trigger.hover(t.color("surface-hover")))
            .focus_ring(2.0, 2.0, k.c.border_focus)
    }
}

/// Compact inline selector cell for the composer context bar (`Agent`, `Model`, `Thinking`,
/// `Worktree`).
pub(crate) struct InlineTrigger<'a> {
    pub key: &'a str,
    pub role: &'static str,
    pub aria_label: String,
    pub help: &'a str,
    pub prefix: &'a str,
    pub value: &'a str,
    pub show_prefix: bool,
    pub open: bool,
    pub disabled: bool,
    pub weight: f32,
    pub compact: bool,
    pub height: f32,
    pub font: TextStyle,
}

/// Shared inline bar trigger with optional prefix, truncated value, and rotating selector chevron.
pub(crate) fn inline_trigger_with_keys<S: 'static>(
    props: InlineTrigger<'_>,
    press: impl Fn(&mut S, &mut Tx) + 'static,
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let pad_x = t
        .space(if props.compact { Space::Xs } else { Space::Sm })
        .px();
    let value_ink = if props.disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let mut trigger = row()
        .key(props.key)
        .role(props.role)
        .has_popup(HasPopup::Listbox)
        .label(props.aria_label)
        .help(props.help)
        .expanded(props.open)
        .disabled(props.disabled)
        .focusable(!props.disabled)
        .grow(props.weight)
        .shrink()
        .min_w(0.0)
        .h(props.height)
        .px(pad_x)
        .gap(t.space(Space::Xs).px())
        .center_y()
        .motion(Spring::NONE);
    if props.show_prefix && !props.prefix.is_empty() {
        trigger = trigger.child(
            text(props.prefix)
                .key(format!("{}:prefix", props.key))
                .font(props.font.clone())
                .color(t.color("text-muted"))
                .a11y_hidden(),
        );
    }
    trigger = trigger
        .child(
            text(props.value)
                .key(format!("{}:value", props.key))
                .font(props.font)
                .color(value_ink)
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .truncate()
                .a11y_hidden(),
        )
        .child(disclosure::selector_chevron(props.open, 12.0).color(t.color("text-muted")));
    if props.disabled {
        trigger = trigger.opacity(DISABLED_TRIGGER_OPACITY);
    } else {
        trigger = trigger
            .cursor(rune::Cursor::Pointer)
            .hover(t.color("surface-interactive-hover"))
            .on_press(press)
            .on_key(on_key);
    }
    trigger.focus_ring(1.0, -1.0, k.c.border_focus)
}

/// Compact icon + chevron inline combobox cell (narrow composer worktree slot).
#[allow(clippy::too_many_arguments)]
pub(crate) fn inline_icon_trigger<S: 'static>(
    key: &'static str,
    aria_label: String,
    leading_icon: &'static rune::Icon,
    height: f32,
    open: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
    on_key: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let ink = if disabled {
        t.color("text-muted")
    } else {
        t.color("text-primary")
    };
    let visual = row()
        .min_w(0.0)
        .h(height)
        .px(t.space(Space::Xs).px())
        .gap(t.space(Space::Xxs).px())
        .center_y()
        .motion(Spring::NONE)
        .child(rune::icon(leading_icon, 13.0).color(ink).a11y_hidden())
        .child(disclosure::selector_chevron(open, 12.0).color(t.color("text-muted")));
    let mut cell = wire_trigger_aria(
        visual,
        TriggerAria {
            key: key.to_owned(),
            label: &aria_label,
            current: None,
            controls: None,
            open,
            disabled,
            disabled_reason: None,
            help: Some(&aria_label),
            description: None,
        },
    );
    if disabled {
        cell = cell.opacity(DISABLED_TRIGGER_OPACITY);
    } else {
        cell = cell
            .cursor(rune::Cursor::Pointer)
            .hover(t.color("surface-interactive-hover"))
            .on_press(press)
            .on_key(on_key);
    }
    cell.focus_ring(1.0, -1.0, k.c.border_focus)
}
