//! Right-panel Status tab visual primitives:
//! - ST1: Session automations block (live rows, pause/resume/delete actions, collapsible done group)
//! - ST4: Solid-faithful plugin rows (display name, state subtitle, compact `…` menu, green switches,
//!   uppercase GLOBAL/PROJET columns, compact `+` icon button)
//! - ST5/ST6: Customize trigger beside right-panel tabs, customization popover, section drag handles
//! - ST7: Compact small-caps token metric chips (`ENTRÉE`, `SORTIE`, `RAISONNEMENT`, `COÛT`)

use crate::{
    Length, Space, TextRole, git_panel, kit,
    layout::{self, Layout, enter_action},
    tokens,
};
use rune::{Cursor, El, Icon, TextStyle, Tx, col, el, icon, row, text};
use rune_kit::{Checkbox, ControlSize, IconButton, IconButtonVariant};
use std::rc::Rc;

const COMPACT_ICON_BTN: f32 = 24.0;
const SCOPE_COL_WIDTH: f32 = 48.0;
const CHIP_HEIGHT: f32 = 22.0;

pub static SETTINGS_2: Icon = Icon {
    name: "lucide-settings-2",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M20 7h-9"/><path d="M14 17H5"/><circle cx="17" cy="17" r="3"/><circle cx="7" cy="7" r="3"/></g>"#,
};

pub static GRIP_VERTICAL: Icon = Icon {
    name: "lucide-grip-vertical",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="9" cy="12" r="1"/><circle cx="9" cy="5" r="1"/><circle cx="9" cy="19" r="1"/><circle cx="15" cy="12" r="1"/><circle cx="15" cy="5" r="1"/><circle cx="15" cy="19" r="1"/></g>"#,
};

pub static PAUSE: Icon = Icon {
    name: "lucide-pause",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="14" y="4" width="4" height="16" rx="1"/><rect x="6" y="4" width="4" height="16" rx="1"/></g>"#,
};

pub static PLAY: Icon = Icon {
    name: "lucide-play",
    view: 24.0,
    body: r#"<polygon points="6 3 20 12 6 21 6 3" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static TRASH_2: Icon = Icon {
    name: "lucide-trash-2",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 6h18"/><path d="M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6"/><path d="M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2"/><line x1="10" x2="10" y1="11" y2="17"/><line x1="14" x2="14" y1="11" y2="17"/></g>"#,
};

pub static MORE_HORIZONTAL: Icon = Icon {
    name: "lucide-more-horizontal",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/><circle cx="5" cy="12" r="1"/></g>"#,
};

pub static PLUS: Icon = Icon {
    name: "lucide-plus-compact",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h14"/><path d="M12 5v14"/></g>"#,
};

pub static ARROW_UP: Icon = Icon {
    name: "lucide-chevron-up-sm",
    view: 24.0,
    body: r#"<path d="m18 15-6-6-6 6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static ARROW_DOWN: Icon = Icon {
    name: "lucide-chevron-down-sm",
    view: 24.0,
    body: r#"<path d="m6 9 6 6 6-6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// ST6: Right-panel customize trigger (`.icon-toggle` button with Settings2 sliders icon).
pub fn customize_trigger<S: 'static>(
    label: &str,
    open: bool,
    touch: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let mut k = kit(dark).clone();
    if open {
        let tint = t
            .color("accent-primary")
            .mix(t.color("text-on-accent"), 0.2)
            .mix(t.color("surface-base"), 0.1);
        k.c.pressed = tint.alpha(0.44);
        k.c.hover = tint.alpha(0.56);
    }
    let action = Rc::new(press);
    let on_press = action.clone();
    IconButton::new(&SETTINGS_2)
        .label(label)
        .help(label)
        .variant(IconButtonVariant::GhostMuted)
        .control_size(if touch {
            ControlSize::Large
        } else {
            ControlSize::Regular
        })
        .expanded(open)
        .on_press_tx(move |s, tx| on_press(s, tx))
        .build(&k)
        .on_key(enter_action(action))
        .key("right-panel-customize-toggle")
}

/// ST6: Right-panel header bar with the customize icon button positioned to the left of the tabs.
pub fn right_panel_header(left: bool, right: bool, touch: bool, customize: El, tabs: El) -> El {
    let t = tokens(layout::dark());
    let control = t
        .length(if touch {
            Length::TouchCompact
        } else {
            Length::IconButton
        })
        .px();
    let inset = |reserve| {
        if reserve {
            t.space(Space::Xs).px() + control + t.space(Space::Sm).px()
        } else {
            t.space(Space::Sm).px()
        }
    };
    let border = t.metric("tabActive", "borderBottomWidth").px();
    let edge = t.color("tab-border");
    row()
        .w_full()
        .h(t.length(Length::PanelHeader).px())
        .items_end()
        .fill(t.color("surface-shade-light"))
        .child(
            row()
                .h_full()
                .pl(inset(left))
                .pr(t.space(Space::Xs).px())
                .items_center()
                .border_sides([0.0, 0.0, border, 0.0], edge)
                .border_layout()
                .child(customize),
        )
        .child(tabs)
        .child(
            el().grow(1.0)
                .min_w(inset(right))
                .h_full()
                .border_sides([0.0, 0.0, border, 0.0], edge)
                .border_layout(),
        )
}

/// ST5/ST6: Floating popover for right-panel tabs and Status sections customization.
pub fn customization_popover<S: 'static>(
    title: &str,
    rows: impl IntoIterator<Item = El>,
    reset_label: &str,
    on_reset: impl Fn(&mut S, &mut Tx) + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let dismiss_key = Rc::new(on_dismiss);
    let dismiss_outside = dismiss_key.clone();
    let reset_btn = layout::button_tx(reset_label, false, on_reset)
        .full_width()
        .key("right-panel-customize-reset");
    col()
        .key("right-panel-customization-popover")
        .role("group")
        .label(title)
        .pin(
            Some(t.space(Space::Sm).px()),
            Some(t.length(Length::PanelHeader).px() + t.space(Space::Xs).px()),
            None,
            None,
        )
        .raise()
        .w(272.0)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .modal_tx(false, move |s, tx| dismiss_outside(s, tx))
        .on_key(move |s, key, tx| {
            if key.mods == rune::Mods::default() && key.key == rune::Key::Escape {
                dismiss_key(s, tx);
                true
            } else {
                false
            }
        })
        .children(rows)
        .child(reset_btn)
}

/// ST6: Parent "Status" row in customization popover with expand chevron.
pub fn customization_status_parent_row<S: 'static>(
    label: &str,
    expanded: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (glyph, directional) = if expanded {
        (&git_panel::CHEVRON_DOWN, false)
    } else {
        (&git_panel::CHEVRON_RIGHT, true)
    };
    let mut chev = icon(glyph, 12.0).color(t.color("text-muted")).a11y_hidden();
    if directional {
        chev = chev.mirror_in_rtl();
    }
    let action = Rc::new(toggle);
    let on_press = action.clone();
    row()
        .key("right-panel-customize-status-group")
        .w_full()
        .min_h(26.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Xs).px())
        .role("button")
        .label(label)
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("menu-item-hover-bg"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
        .child(chev)
        .child(
            text(label)
                .text_role(TextRole::Body)
                .color(t.color("text-primary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
}

/// ST6: Checkbox row in customization popover (for tabs or indented Status sections) with optional
/// up/down reorder buttons.
#[allow(clippy::too_many_arguments)]
pub fn customization_item_row<S: 'static>(
    key: String,
    label: &str,
    checked: bool,
    disable_uncheck: bool,
    indented: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
    reorder: Option<(
        &str,
        bool,
        Rc<dyn Fn(&mut S, &mut Tx)>,
        &str,
        bool,
        Rc<dyn Fn(&mut S, &mut Tx)>,
    )>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = &*kit(dark);
    let mut checkbox = Checkbox::new(checked).label(label);
    if !disable_uncheck {
        let on_toggle = Rc::new(on_toggle);
        checkbox = checkbox.on_toggle_tx(move |s, tx| on_toggle(s, tx));
    } else {
        checkbox = checkbox.disabled(true);
    }
    let mut r = row()
        .key(key)
        .w_full()
        .min_h(26.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(if indented {
            t.space(Space::Lg).px()
        } else {
            t.space(Space::Xs).px()
        })
        .pr(t.space(Space::Xs).px())
        .child(checkbox.build(k).grow(1.0).min_w(0.0).shrink());

    if let Some((up_label, can_up, on_up, down_label, can_down, on_down)) = reorder {
        r = r
            .child(compact_icon_button(
                &ARROW_UP,
                up_label,
                !can_up,
                false,
                move |s, tx| on_up(s, tx),
            ))
            .child(compact_icon_button(
                &ARROW_DOWN,
                down_label,
                !can_down,
                false,
                move |s, tx| on_down(s, tx),
            ));
    }
    r
}

/// Semantic drag step reported by [`status_section_header`]'s reorder grip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionDrag {
    Start,
    Step(i8),
    End,
}

/// ST5: Status section header with chevron, title, optional inline content (e.g. Tokens chips),
/// optional header actions, info icon, and drag/keyboard reorder grip handle.
#[allow(clippy::too_many_arguments)]
pub fn status_section_header<S: 'static>(
    section_id: &str,
    title: &str,
    expanded: bool,
    inline_content: Option<El>,
    summary: Option<&str>,
    info: Option<El>,
    grip_label: &str,
    dragging: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
    on_drag: impl Fn(&mut S, SectionDrag, &mut Tx) + 'static,
    on_move_key: impl Fn(&mut S, i8, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (glyph, directional) = if expanded {
        (&git_panel::CHEVRON_DOWN, false)
    } else {
        (&git_panel::CHEVRON_RIGHT, true)
    };
    let mut chev = icon(glyph, 12.0).color(t.color("text-muted")).a11y_hidden();
    if directional {
        chev = chev.mirror_in_rtl();
    }
    let header_font = TextStyle::new(
        t.text(TextRole::Body).size,
        t.number("font-weight-semibold").px(),
    );
    let action = Rc::new(toggle);
    let on_press = action.clone();
    let mut trigger = row()
        .key("trigger")
        .grow(1.0)
        .min_w(0.0)
        .min_h(28.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .px(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
        .child(chev)
        .child(
            text(title)
                .font(header_font)
                .color(t.color("text-secondary"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    if let Some(inline) = inline_content {
        trigger = trigger.child(inline);
    } else if let Some(summary) = summary {
        trigger = trigger.child(
            text(summary)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    } else {
        trigger = trigger.child(el().grow(1.0).min_w(0.0));
    }

    const DRAG_STEP_PX: f32 = 36.0;
    let grip = row()
        .key(format!("status-grip-{section_id}"))
        .size(20.0, 24.0)
        .center()
        .role("button")
        .label(grip_label)
        .help(grip_label)
        .focusable(true)
        .cursor(Cursor::Grab)
        .hover(t.color("message-part-hover"))
        .on_drag(
            move |s: &mut S, drag: &mut rune::Drag, tx: &mut Tx| match drag.phase {
                rune::Phase::Down => {
                    drag.data = 0.0;
                    on_drag(s, SectionDrag::Start, tx);
                }
                rune::Phase::Move => {
                    let delta = drag.dy - drag.data;
                    if delta.abs() >= DRAG_STEP_PX {
                        let dir = if delta < 0.0 { -1 } else { 1 };
                        drag.data += if dir < 0 { -DRAG_STEP_PX } else { DRAG_STEP_PX };
                        on_drag(s, SectionDrag::Step(dir), tx);
                    }
                }
                rune::Phase::Up => {
                    on_drag(s, SectionDrag::End, tx);
                }
            },
        )
        .on_key(move |s, event, tx| {
            if event.mods != rune::Mods::default() {
                return false;
            }
            match event.key {
                rune::Key::Up => {
                    on_move_key(s, -1, tx);
                    true
                }
                rune::Key::Down => {
                    on_move_key(s, 1, tx);
                    true
                }
                _ => false,
            }
        })
        .child(
            icon(&GRIP_VERTICAL, 12.0)
                .color(t.color("text-muted"))
                .a11y_hidden(),
        );

    let mut bar = row()
        .w_full()
        .items_center()
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .pr(t.space(Space::Xs).px())
        .child(trigger)
        .children(info)
        .child(grip);
    if dragging {
        bar = bar.opacity(0.75);
    }
    bar
}

/// ST1: Automations badge tone matching Solid `.session-automation-badge`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutomationBadgeTone {
    Active,
    Paused,
    Done,
    Failed,
}

/// ST1: Container block above the Status sections (matching `status-automations.css`).
pub fn automations_block(label: &str, children: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    col()
        .key("status-automations-block")
        .full_width()
        .role("group")
        .label(label)
        .fill(t.color("surface-canvas"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .children(children)
}

/// ST1: Single automation row with status badge, title, schedule/run count, pause/resume, delete.
#[allow(clippy::too_many_arguments)]
pub fn automation_row<S: 'static>(
    id: &str,
    status_label: &str,
    tone: AutomationBadgeTone,
    name: &str,
    meta: &str,
    tooltip: &str,
    show_divider: bool,
    busy: bool,
    on_detail: impl Fn(&mut S, &mut Tx) + 'static,
    pause_action: Option<(bool, &str, Box<dyn Fn(&mut S, &mut Tx)>)>,
    delete_label: &str,
    on_delete: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (badge_bg, badge_fg) = match tone {
        AutomationBadgeTone::Active => (t.color("badge-success-bg"), t.color("status-success")),
        AutomationBadgeTone::Failed => (t.color("status-error-bg"), t.color("status-error")),
        AutomationBadgeTone::Paused => (t.color("status-starting-bg"), t.color("status-warning")),
        AutomationBadgeTone::Done => (t.color("status-stopped-bg"), t.color("text-muted")),
    };
    let badge_font = TextStyle::new(10.0, t.number("font-weight-medium").px());
    let badge = row()
        .key(format!("automation-badge-{id}"))
        .center()
        .px(t.space(Space::Xs).px() + 2.0)
        .py(2.0)
        .radius(t.length(Length::ChipRadius).px())
        .fill(badge_bg)
        .child(text(status_label).font(badge_font).color(badge_fg));

    let detail_action = Rc::new(on_detail);
    let detail_press = detail_action.clone();
    let summary_label = if meta.is_empty() {
        format!("{status_label} · {name}")
    } else {
        format!("{status_label} · {name} · {meta}")
    };
    let summary_btn = row()
        .key(format!("automation-summary-{id}"))
        .grow(1.0)
        .min_w(0.0)
        .min_h(24.0)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .role("button")
        .label(&summary_label)
        .help(tooltip)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .on_press_tx(move |s, tx| detail_press(s, tx))
        .on_key(enter_action(detail_action))
        .child(badge)
        .child(
            text(name)
                .text_role(TextRole::Body)
                .color(t.color("text-primary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .children((!meta.is_empty()).then(|| {
            text(meta)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate()
                .shrink()
                .min_w(0.0)
        }));

    let mut line = row()
        .key(format!("automation-row-{id}"))
        .full_width()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Md).px())
        .pr(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .child(summary_btn);

    if let Some((paused, toggle_label, on_toggle)) = pause_action {
        let glyph = if paused { &PLAY } else { &PAUSE };
        let on_toggle = Rc::new(on_toggle);
        line = line.child(
            compact_ghost_button(glyph, toggle_label, busy, move |s, tx| on_toggle(s, tx))
                .key(format!("automation-toggle-{id}")),
        );
    }

    line = line.child(
        compact_ghost_button(&TRASH_2, delete_label, busy, on_delete)
            .key(format!("automation-delete-{id}")),
    );

    if show_divider {
        line = line
            .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
            .border_layout();
    }
    line
}

/// ST1: Collapsible `Terminées (N)` row matching `.session-automations-done-toggle`.
pub fn automations_done_toggle<S: 'static>(
    label: &str,
    expanded: bool,
    show_divider: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let (glyph, directional) = if expanded {
        (&git_panel::CHEVRON_DOWN, false)
    } else {
        (&git_panel::CHEVRON_RIGHT, true)
    };
    let mut chev = icon(glyph, 12.0).color(t.color("text-muted")).a11y_hidden();
    if directional {
        chev = chev.mirror_in_rtl();
    }
    let action = Rc::new(press);
    let on_press = action.clone();
    let mut btn = row()
        .key("status-automations-done-toggle")
        .full_width()
        .min_h(26.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Md).px())
        .pr(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .role("button")
        .label(label)
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("surface-hover-overlay"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
        .child(chev)
        .child(
            text(label)
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if show_divider {
        btn = btn
            .border_sides([1.0, 0.0, 0.0, 0.0], t.color("border-base"))
            .border_layout();
    }
    btn
}

/// ST4: Compact 24×24 square icon button matching `.plugin-controls .icon-button-compact`.
pub fn compact_icon_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    expanded: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let action = Rc::new(press);
    let on_press = action.clone();
    let mut btn = row()
        .size(COMPACT_ICON_BTN, COMPACT_ICON_BTN)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .expanded(expanded)
        .disabled(disabled)
        .focusable(!disabled)
        .radius(0.0)
        .fill(t.color("surface-control"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(icon(glyph, 14.0).color(t.color("text-muted")).a11y_hidden());
    if disabled {
        btn = btn.opacity(0.5);
    } else {
        btn = btn
            .hover(t.color("surface-hover-overlay"))
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(enter_action(action));
    }
    btn
}

fn compact_ghost_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let action = Rc::new(press);
    let on_press = action.clone();
    let mut btn = row()
        .size(COMPACT_ICON_BTN, COMPACT_ICON_BTN)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .disabled(disabled)
        .focusable(!disabled)
        .radius(0.0)
        .child(icon(glyph, 14.0).color(t.color("text-muted")).a11y_hidden());
    if disabled {
        btn = btn.opacity(0.5);
    } else {
        btn = btn
            .hover(t.color("surface-hover-overlay"))
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(enter_action(action));
    }
    btn
}

/// ST4: Green rounded activation switch matching Solid's `PluginActivationSwitch` (`color="success"`,
/// `switches.css` circular thumb inside capsule track).
pub fn success_switch<S: 'static>(
    label: &str,
    checked: bool,
    disabled: bool,
    locked: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let mut k = kit(dark).clone();
    k.c.bg_accent = t.color("status-success");
    let sw = rune_kit::Switch::new(checked)
        .control_size(ControlSize::Small)
        .label(label)
        .hide_label()
        .disabled(disabled || locked)
        .on_toggle(toggle)
        .build(&k);
    if locked { sw.opacity(0.45) } else { sw }
}

/// ST4: Plugins section header row (`[RefreshCw] [+]   GLOBAL   PROJET`), matching `plugin-controls.css`.
pub fn plugins_header_row(
    actions: El,
    global_label: &str,
    project_label: &str,
    project_unavailable_tip: Option<&str>,
) -> El {
    let t = tokens(layout::dark());
    let scope_font = TextStyle::new(10.0, t.number("font-weight-medium").px());
    let muted = t.color("text-muted");
    let global_el = row().w(SCOPE_COL_WIDTH).center().child(
        text(global_label.to_uppercase())
            .key("plugins-scope-global")
            .font(scope_font)
            .color(muted)
            .truncate(),
    );
    let mut project_text = text(project_label.to_uppercase())
        .key("plugins-scope-project")
        .font(scope_font)
        .color(muted)
        .truncate();
    if let Some(tip) = project_unavailable_tip {
        project_text = project_text.help(tip).description(tip);
    }
    let project_el = row().w(SCOPE_COL_WIDTH).center().child(project_text);
    row()
        .full_width()
        .center_y()
        .px(t.space(Space::Sm).px())
        .gap(t.space(Space::Xs).px())
        .child(actions.grow(1.0).min_w(0.0))
        .child(global_el)
        .child(project_el)
}

/// ST4: Tone of the single runtime state line under a plugin/integration row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginStateTone {
    Info,
    Action,
    Warning,
}

/// ST4: Solid-faithful plugin row with human display name, optional version, compact `…` menu button,
/// aligned green switches under GLOBAL/PROJET, and optional real runtime state subtitle underneath.
#[allow(clippy::too_many_arguments)]
pub fn plugin_control_row(
    row_key: String,
    name: &str,
    version: Option<&str>,
    details: &str,
    leading: Option<El>,
    badge: Option<El>,
    overflow_trigger: Option<El>,
    global_switch: Option<El>,
    project_switch: Option<El>,
    state_line: Option<(&str, PluginStateTone)>,
    overflow_menu: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let name_font = TextStyle::new(
        t.text(TextRole::Body).size,
        t.number("font-weight-medium").px(),
    );
    let version_font = TextStyle::new(10.0, t.number("font-weight-regular").px());
    let mut identity = row()
        .grow(1.0)
        .min_w(0.0)
        .center_y()
        .gap(t.space(Space::Xs).px())
        .children(leading)
        .child(
            text(name)
                .font(name_font)
                .color(t.color("text-primary"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    if let Some(ver) = version {
        identity = identity.child(
            text(ver)
                .font(version_font)
                .color(t.color("text-muted"))
                .truncate()
                .max_w(96.0)
                .shrink()
                .min_w(0.0),
        );
    }
    identity = identity
        .children(badge)
        .child(el().grow(1.0).min_w(0.0))
        .children(overflow_trigger);

    let mut top = row()
        .full_width()
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(identity);
    if let Some(g) = global_switch {
        top = top.child(row().w(SCOPE_COL_WIDTH).center().child(g));
    }
    if let Some(p) = project_switch {
        top = top.child(row().w(SCOPE_COL_WIDTH).center().child(p));
    }

    let mut card = col()
        .key(row_key)
        .full_width()
        .inset_surface()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px() + 1.0)
        .border(1.0, t.color("border-base"))
        .border_layout()
        .role("group")
        .label(name)
        .help(details)
        .description(details)
        .child(top);

    if let Some((line, tone)) = state_line {
        let color = match tone {
            PluginStateTone::Info => t.color("text-muted"),
            PluginStateTone::Action => t.color("accent-primary"),
            PluginStateTone::Warning => t.color("status-warning"),
        };
        card = card.child(
            row().full_width().pt(2.0).child(
                text(line)
                    .text_role(TextRole::Small)
                    .color(color)
                    .truncate()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0),
            ),
        );
    }

    if let Some(menu) = overflow_menu {
        card = card.child(menu);
    }
    card
}

/// ST4: Inline square overflow menu card rendered below an expanded plugin row's `…` button.
pub fn plugin_overflow_menu<S: 'static>(
    key: String,
    info: Option<&str>,
    items: Vec<El>,
    on_close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let close_key = Rc::new(on_close);
    let mut box_el = col()
        .key(key)
        .full_width()
        .mt(t.space(Space::Xs).px())
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .py(t.space(Space::Xxs).px())
        .role("menu")
        .on_key(move |s, event, tx| {
            if event.mods == rune::Mods::default() && event.key == rune::Key::Escape {
                close_key(s, tx);
                true
            } else {
                false
            }
        });
    if let Some(info_text) = info {
        box_el = box_el.child(
            row()
                .full_width()
                .px(t.space(Space::Sm).px())
                .py(t.space(Space::Xs).px())
                .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
                .border_layout()
                .child(
                    text(info_text)
                        .text_role(TextRole::Small)
                        .color(t.color("text-muted"))
                        .wrap()
                        .grow(1.0)
                        .shrink()
                        .min_w(0.0),
                ),
        );
    }
    box_el.children(items)
}

/// ST4: Single menu item inside a plugin row overflow menu.
pub fn plugin_overflow_item<S: 'static>(
    key: String,
    label: &str,
    help: Option<&str>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let action = Rc::new(press);
    let on_press = action.clone();
    let mut item = row()
        .key(key)
        .full_width()
        .min_h(26.0)
        .items_center()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .role("menuitem")
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .child(
            text(label)
                .text_role(TextRole::Body)
                .color(if disabled {
                    t.color("text-muted")
                } else {
                    t.color("text-primary")
                })
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        );
    if let Some(tip) = help {
        item = item.help(tip).description(tip);
    }
    if disabled {
        item = item.opacity(0.5);
    } else {
        item = item
            .hover(t.color("menu-item-hover-bg"))
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(enter_action(action));
    }
    item
}

/// ST7: Compact small-caps token metric chip matching Solid `usage-metrics.css`
/// (`ENTRÉE 669K`, `SORTIE 31K`, `RAISONNEMENT 32K`, `COÛT Inclus`).
pub fn token_metric_chip(label: &str, value: &str, full: &str) -> El {
    let t = tokens(layout::dark());
    let caption = format!("{label}: {full}");
    let label_font = TextStyle::new(9.0, t.number("font-weight-medium").px());
    let value_font = TextStyle::new(10.0, t.number("font-weight-semibold").px());
    row()
        .min_h(CHIP_HEIGHT)
        .items_center()
        .gap(5.0)
        .px(t.space(Space::Sm).px())
        .py(2.0)
        .radius(t.length(Length::ChipRadius).px())
        .border(1.0, t.color("border-base"))
        .border_layout()
        .label(caption.clone())
        .help(caption)
        .child(
            text(label.to_uppercase())
                .font(label_font)
                .color(t.color("text-muted")),
        )
        .child(text(value).font(value_font).color(t.color("text-primary")))
}

/// ST7: Wrapping row of compact small-caps token chips for the Status tab.
pub fn token_metrics_row(key: &str, chips: impl IntoIterator<Item = El>) -> El {
    let t = tokens(layout::dark());
    row()
        .key(key)
        .full_width()
        .wrap()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .children(chips)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn token_chip_uses_uppercase_label_and_compact_height() {
        for dark in [false, true] {
            let mut rt = Runtime::new(
                dark,
                |dark, _| {
                    layout::with_appearance(*dark, || {
                        col().w_full().h_full().child(token_metrics_row(
                            "chips",
                            [token_metric_chip("Entrée", "669K", "669 000").key("chip-in")],
                        ))
                    })
                },
                (200.0, 60.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let a11y = rt.accessibility_json().to_string();
            assert!(a11y.contains("Entrée: 669 000"));
            let chip = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("chip-in"))
                .expect("chip");
            assert!(
                (chip.rect[3] - CHIP_HEIGHT).abs() < 2.0,
                "compact chip height expected ~22px, got {:?}",
                chip.rect
            );
        }
    }

    #[test]
    fn success_switch_uses_status_success_fill_when_checked() {
        for dark in [false, true] {
            let expected = tokens(dark).color("status-success");
            let mut rt = Runtime::new(
                dark,
                |dark, _| {
                    layout::with_appearance(*dark, || {
                        success_switch("Plugin — Global", true, false, false, |_: &mut bool| {})
                            .key("green-switch")
                    })
                },
                (120.0, 60.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let painted_green = rt.elements().iter().any(|e| e.fill == expected);
            assert!(
                painted_green,
                "checked success_switch must use status-success color (dark={dark})"
            );
        }
    }

    #[test]
    fn right_panel_header_places_customize_button_before_tabs() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                layout::with_appearance(true, || {
                    let trigger = customize_trigger("Customize", false, false, |_: &mut (), _| {});
                    let tabs = crate::shell::panel_tabs(
                        "Right panel",
                        &["Status", "Files"],
                        0,
                        |_: &mut (), _, _| {},
                    );
                    right_panel_header(false, true, false, trigger, tabs)
                })
            },
            (360.0, 60.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let customize = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("right-panel-customize-toggle"))
            .expect("customize trigger");
        let tab0 = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("right-panel-tab-0"))
            .expect("tab 0");
        assert!(
            customize.rect[0] < tab0.rect[0],
            "customize trigger must sit to the left of tab 0: {:?} vs {:?}",
            customize.rect,
            tab0.rect
        );
    }
}
