//! Right-panel Status tab visual primitives:
//! - ST1: Session automations block (live rows, pause/resume/delete actions, collapsible done group)
//! - ST4: Solid-faithful plugin rows (display name, state subtitle, compact `…` menu, green switches,
//!   uppercase GLOBAL/PROJET columns, compact `+` icon button)
//! - ST5/ST6: Customize trigger beside right-panel tabs, customization popover, section drag handles
//! - ST7: Compact small-caps token metric chips (`ENTRÉE`, `SORTIE`, `RAISONNEMENT`, `COÛT`)

use crate::{
    Length, Space, TextRole, action_menu, git_panel, kit,
    layout::{self, Layout, enter_action},
    tokens,
};
use rune::{Cursor, El, Icon, Span, TextStyle, Tx, col, el, icon, rich, row, text};
use rune_kit::{Checkbox, ControlSize, IconButton, IconButtonVariant};
use std::rc::Rc;

pub(crate) mod overlays;
pub use overlays::{Hints, collect_overlays, info_tip};
mod section_drag;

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

pub static ZAP: Icon = Icon {
    name: "lucide-zap",
    view: 24.0,
    body: r#"<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static SHIELD: Icon = Icon {
    name: "lucide-shield",
    view: 24.0,
    body: r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

/// ST8: Full-width two-segment Permissions mode toggle matching Solid `ConversationPermissions`:
/// square `.window-action.icon-toggle` buttons with `Zap`/`Shield` icons and blue active tint.
pub fn permissions_toggle<S: 'static>(
    label: &str,
    options: [&str; 2],
    selected: Option<usize>,
    disabled: bool,
    locale: &str,
    choose: impl Fn(&mut S, usize) + Clone + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = &*kit(dark);
    let rtl = crate::catalogue::direction(locale) == "rtl";
    let (active_bg, active_hover) = t.icon_toggle_active_fills();
    let control_bg = t.color("surface-control");
    let inactive_hover = t.color("surface-hover");
    let border = t.color("border-base");
    let control_h = t.length(Length::Control).px();
    let icons = [&ZAP, &SHIELD];

    let mut group = row()
        .full_width()
        .role("radiogroup")
        .focus_group()
        .label(label)
        .aria_disabled(disabled)
        .fill(control_bg);

    for (index, option) in options.iter().enumerate() {
        let active = selected == Some(index);
        let fg = if active {
            t.color("text-primary")
        } else {
            t.color("text-secondary")
        };
        let (fill, hover_fill) = if active {
            (active_bg, active_hover)
        } else {
            (control_bg, inactive_hover)
        };
        let borders = if index == 0 {
            [1.0, 1.0, 1.0, 1.0]
        } else if rtl {
            [1.0, 0.0, 1.0, 1.0]
        } else {
            [1.0, 1.0, 1.0, 0.0]
        };
        let on_pick = choose.clone();
        let mut segment = row()
            .key(format!("segment{index}"))
            .grow(1.0)
            .min_w(0.0)
            .shrink()
            .min_h(control_h)
            .center()
            .px(t.space(Space::Sm).px())
            .py(t.space(Space::Xs).px())
            .gap(t.space(Space::Xs).px())
            .radius(0.0)
            .fill(fill)
            .border_sides(borders, border)
            .border_layout()
            .role("radio")
            .label(*option)
            .position_in_set(index + 1, 2)
            .checked(active)
            .focusable(true)
            .focus_selected(active)
            .focus_ring(2.0, 2.0, k.c.border_focus)
            .child(
                icon(icons[index], 14.0)
                    .key(format!("permission-mode-icon-{index}"))
                    .color(fg)
                    .a11y_hidden(),
            )
            .child(
                text(*option)
                    .text_role(TextRole::Small)
                    .color(fg)
                    .truncate()
                    .shrink()
                    .min_w(0.0)
                    .a11y_hidden(),
            );
        if !disabled {
            segment = segment
                .hover(hover_fill)
                .on_press(move |s: &mut S| on_pick(s, index));
        } else {
            segment = segment.opacity(0.65);
        }
        group = group.child(segment);
    }

    let on_commit = choose;
    group.on_key(move |s, event, tx| {
        if event.mods != rune::Mods::default() {
            return false;
        }
        let Some(index) = tx
            .focused()
            .and_then(|key| key.strip_prefix("segment"))
            .and_then(|idx| idx.parse::<usize>().ok())
            .filter(|idx| *idx < 2)
        else {
            return false;
        };
        let next = match event.key {
            rune::Key::Left if !rtl => (index + 1) % 2,
            rune::Key::Right if rtl => (index + 1) % 2,
            rune::Key::Right | rune::Key::Left | rune::Key::Down | rune::Key::Up => (index + 1) % 2,
            rune::Key::Home => 0,
            rune::Key::End => 1,
            rune::Key::Enter => {
                if !disabled && !tx.key_repeat() {
                    on_commit(s, index);
                }
                return true;
            }
            rune::Key::Text(ref ch) if ch == " " => {
                if !disabled && !tx.key_repeat() {
                    on_commit(s, index);
                }
                return true;
            }
            _ => return false,
        };
        tx.focus(format!("segment{next}"), true);
        true
    })
}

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
        .on_mount(|_: &mut S, tx| {
            tx.focus("right-panel-customization-popover", tx.focus_visible());
        })
        .on_background_press_tx(|_: &mut S, tx| tx.live_only())
        .on_key(move |s, key, tx| {
            if key.mods == rune::Mods::default() && key.key == rune::Key::Escape {
                on_dismiss(s, tx);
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

/// ST5/ST9/ST11/ST15: Status section header with chevron, small muted regular title, optional
/// inline content (e.g. Tokens chips directly on the title row), info icon, and reorder grip.
#[allow(clippy::too_many_arguments)]
pub fn status_section_header<S: 'static>(
    section_id: &str,
    title: &str,
    expanded: bool,
    inline_chips: Option<Vec<El>>,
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
    let mut chev = icon(glyph, 14.0)
        .color(t.color("text-secondary"))
        .a11y_hidden();
    if directional {
        chev = chev.mirror_in_rtl();
    }
    let header_font = TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-regular").px(),
    );
    let action = Rc::new(toggle);
    let on_press = action.clone();
    let has_inline_chips = inline_chips.is_some();
    let section_left = row()
        .min_h(22.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .child(chev)
        .child(
            text(title)
                .font(header_font)
                .color(t.color("text-secondary"))
                .truncate()
                .shrink()
                .min_w(0.0),
        );
    let mut trigger = row()
        .key("trigger")
        .label(title)
        .grow(1.0)
        .min_w(0.0)
        .min_h(36.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .pl(t.space(Space::Md).px())
        .pr(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .role("button")
        .expanded(expanded)
        .focusable(true)
        .hover(t.color("surface-hover-overlay"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
        .child(section_left);
    if let Some(chips) = inline_chips {
        if let Some(summary_text) = summary {
            trigger = trigger
                .label(format!("{title} · {summary_text}"))
                .help(summary_text);
        }
        if expanded {
            // Solid `status-tokens.css`: expanded chips start right beside `Tokens` and wrap
            // cleanly on the title row.
            trigger = trigger.flex_wrap().children(chips);
        } else {
            // Solid `status-tokens.css`: collapsed chips stay inline on one clipped strip.
            trigger = trigger.child(
                row()
                    .key("status-session-usage-strip")
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .items_center()
                    .gap(t.space(Space::Xs).px())
                    .clip_rounded(0.0)
                    .children(chips),
            );
        }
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

    let grip_key = format!("status-grip-{section_id}");
    let dragged_key = grip_key.clone();
    let on_drag = Rc::new(on_drag);
    let grip = row()
        .key(grip_key)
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
                rune::Phase::Down => on_drag(s, SectionDrag::Start, tx),
                rune::Phase::Up if drag.cancelled() => on_drag(s, SectionDrag::End, tx),
                rune::Phase::Up => {
                    let point = drag.window_point();
                    let key = dragged_key.clone();
                    let on_drag = on_drag.clone();
                    tx.read_elements(move |s, elements, tx| {
                        let distance = section_drag::drop_distance(elements, &key, point);
                        for _ in 0..distance.unsigned_abs() {
                            on_drag(s, SectionDrag::Step(distance.signum() as i8), tx);
                        }
                        on_drag(s, SectionDrag::End, tx);
                    });
                }
                rune::Phase::Move => {}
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

    let trailing = row()
        .min_h(26.0)
        .items_center()
        .py(if has_inline_chips && expanded {
            t.space(Space::Xs).px()
        } else {
            0.0
        })
        .children(info)
        .child(grip);

    let mut bar = row()
        .key(format!("status-section-header-{section_id}"))
        .role("group")
        .w_full()
        .pr(t.space(Space::Xs).px())
        .child(trigger)
        .child(trailing);
    bar = if has_inline_chips && expanded {
        bar.items_start()
    } else {
        bar.items_center()
    };
    if dragging {
        bar = bar.opacity(0.75);
    }
    bar
}

/// ST9: Accordion item container matching Solid `.right-panel-accordion-item` + `.right-panel-accordion-content`.
pub fn status_section_item(section_key: &'static str, header: El, body: Option<El>) -> El {
    let t = tokens(layout::dark());
    let mut item = col()
        .key(section_key)
        .full_width()
        .fill(t.color("surface-secondary"))
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
        .border_layout()
        .child(header);
    if let Some(body) = body {
        item = item.child(
            col()
                .full_width()
                .px(t.space(Space::Md).px())
                .pb(t.space(Space::Md).px())
                .child(body),
        );
    }
    item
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
        AutomationBadgeTone::Active => (t.color("badge-neutral-bg"), t.color("badge-neutral-text")),
        AutomationBadgeTone::Failed => (t.color("status-error-bg"), t.color("status-error-fg")),
        AutomationBadgeTone::Paused => {
            (t.color("status-starting-bg"), t.color("status-starting-fg"))
        }
        AutomationBadgeTone::Done => (t.color("status-ready-bg"), t.color("status-ready-fg")),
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
    let summary_key = format!("automation-summary-{id}");
    let summary_btn = row()
        .key(&summary_key)
        .grow(1.0)
        .min_w(0.0)
        .min_h(24.0)
        .items_center()
        .gap(t.space(Space::Sm).px())
        .role("button")
        .label(&summary_label)
        .description(tooltip)
        .focusable(true)
        .hover(t.color("message-part-hover"))
        .on_press_tx(move |s, tx| detail_press(s, tx))
        .child(badge)
        .child(
            text(name)
                .text_role(TextRole::Small)
                .color(t.color("text-primary"))
                .truncate()
                .grow(1.0)
                .shrink()
                .min_w(0.0),
        )
        .children((!meta.is_empty()).then(|| {
            text(meta)
                .key(format!("automation-meta-{id}"))
                .text_role(TextRole::Small)
                .color(t.color("text-muted"))
        }));
    let (heading, details) = tooltip.split_once('\n').unwrap_or((tooltip, ""));
    let summary_btn = overlays::row_hint(
        &summary_key,
        summary_btn,
        heading,
        details,
        detail_action,
        overlays::HintKind::Summary,
    );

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
    let button = compact_icon_trigger(glyph, label, disabled, expanded);
    if disabled {
        return button;
    }
    let action = Rc::new(press);
    let on_press = action.clone();
    button
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
}

fn compact_icon_trigger(glyph: &'static Icon, label: &str, disabled: bool, expanded: bool) -> El {
    let t = tokens(layout::dark());
    let btn = row()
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
        btn.opacity(0.5)
    } else {
        btn.hover(t.color("surface-hover-overlay"))
    }
}

/// Borderless compact 24×24 icon button matching Solid plugin row overflow `…` triggers.
pub fn compact_ghost_icon_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    expanded: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    compact_ghost_button(glyph, label, disabled, press).expanded(expanded)
}

/// Flush-left gray italic empty-state copy matching Solid `.right-panel-empty-text` (no card).
pub fn empty_state_note(message: &str) -> El {
    let t = tokens(layout::dark());
    let size = t.number("font-size-sm").px();
    let font = TextStyle::new(size, t.number("font-weight-regular").px())
        .lh(size * t.number("line-height-normal").px());
    rich(message, vec![Span::new(0, message.len()).italic()])
        .font(font)
        .color(t.color("text-muted"))
        .opacity(0.55)
        .wrap()
        .role("status")
}

/// MCP server status card on `--surface-secondary` with a subtle border, matching Solid `InstanceServiceStatus`.
pub fn mcp_server_card(help_text: &str, child: El) -> El {
    let t = tokens(layout::dark());
    col()
        .full_width()
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base").alpha(0.5))
        .border_layout()
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Sm).px())
        .separate(Space::Xs)
        .help(help_text)
        .child(child)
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

/// ST19: Semantic color variant for compact plugin/integration activation switches, matching Solid
/// `PluginActivationSwitch` (`integration ? "primary" : "success"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchTone {
    /// Recognized integrations use the theme accent (`--accent-primary`, blue).
    Accent,
    /// Plain plugins use the green status-success tint.
    Success,
}

/// ST19: Compact rounded activation switch matching Solid `PluginActivationSwitch`
/// (`Switch size="small"` + `styles/components/switches.css`): 26×12px capsule track,
/// 14×14px circular thumb without dark outline, accent-blue for integrations and green for
/// plain plugins when active, neutral gray when inactive.
pub fn activation_switch<S: 'static>(
    label: &str,
    checked: bool,
    disabled: bool,
    locked: bool,
    tone: SwitchTone,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let active_color = match tone {
        SwitchTone::Accent => t.color("accent-primary"),
        SwitchTone::Success => t.color("status-success"),
    };
    let track_bg = if checked {
        rune::Color {
            a: active_color.a * 0.45,
            ..active_color
        }
    } else {
        let base = t.color("text-muted");
        rune::Color {
            a: base.a * if dark { 0.42 } else { 0.35 },
            ..base
        }
    };
    let thumb_bg = if checked {
        active_color
    } else if dark {
        t.color("text-secondary")
    } else {
        t.color("surface-canvas")
    };
    let track = el()
        .w(26.0)
        .h(12.0)
        .radius(6.0)
        .fill(track_bg)
        .pin(Some(3.0), Some(4.0), None, None)
        .a11y_hidden();
    let thumb_left = if checked { 16.0 } else { 2.0 };
    let thumb = el()
        .w(14.0)
        .h(14.0)
        .radius(7.0)
        .fill(thumb_bg)
        .pin(Some(thumb_left), Some(3.0), None, None)
        .a11y_hidden();

    let inactive = disabled || locked;
    let action = Rc::new(move |s: &mut S, _: &mut Tx| toggle(s));
    let on_press = action.clone();
    let mut sw = row()
        .size(32.0, 20.0)
        .role("switch")
        .label(label)
        .checked(checked)
        .disabled(inactive)
        .focusable(!inactive)
        .focus_ring(2.0, 1.0, t.color("focus-ring-color"))
        .child(track)
        .child(thumb);
    if !inactive {
        sw = sw
            .cursor(Cursor::Pointer)
            .on_press_tx(move |s, tx| on_press(s, tx))
            .on_key(enter_action(action));
    }
    if locked {
        sw.opacity(0.45)
    } else if disabled {
        sw.opacity(0.5)
    } else {
        sw
    }
}

/// ST4/ST19: Green rounded activation switch delegating to [`activation_switch`].
pub fn success_switch<S: 'static>(
    label: &str,
    checked: bool,
    disabled: bool,
    locked: bool,
    toggle: impl Fn(&mut S) + 'static,
) -> El {
    activation_switch(
        label,
        checked,
        disabled,
        locked,
        SwitchTone::Success,
        toggle,
    )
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
        .px(t.space(Space::Sm).px() + 1.0)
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
    overflow_trigger: El,
    global_switch: Option<El>,
    project_switch: Option<El>,
    state_line: Option<(&str, PluginStateTone)>,
) -> El {
    let t = tokens(layout::dark());
    // BA26: matches Solid `.plugin-control-name` (`text-xs font-medium` -> `--font-size-xs` 11px,
    // `--font-weight-medium` 500, `--line-height-normal` 1.5 in `tailwind.config.js`).
    let name_size = t.number("font-size-xs").px();
    let name_font = TextStyle::new(name_size, t.number("font-weight-medium").px())
        .lh(name_size * t.number("line-height-normal").px());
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
    let top = row()
        .full_width()
        .center_y()
        .gap(t.space(Space::Xs).px())
        .child(identity.clip_rounded(0.0))
        .child(overflow_trigger)
        .child(row().w(SCOPE_COL_WIDTH).center().children(global_switch))
        .child(row().w(SCOPE_COL_WIDTH).center().children(project_switch));

    let mut card = col()
        .key(row_key)
        .full_width()
        .min_h(33.0)
        .fill(t.color("surface-secondary"))
        .px(t.space(Space::Sm).px())
        .py(3.5)
        .border(1.0, t.color("border-base").alpha(0.5))
        .border_layout()
        .role("group")
        .label(name)
        .help(details)
        .description(details)
        .child(top)
        .children(badge.map(|badge| row().full_width().child(badge)));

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

    card
}

pub fn plugin_action<S: 'static>(
    key: &str,
    label: &str,
    glyph: &'static Icon,
    disabled: bool,
    select: impl Fn(&mut S, &mut Tx) + 'static,
) -> action_menu::Item<S> {
    let t = tokens(layout::dark());
    let mut item = action_menu::Item::new(key, label, select);
    item.disabled = disabled;
    item.icon = Some(Rc::new(move || {
        icon(glyph, t.metric("actionMenuIcon", "width").px()).color(t.color("text-muted"))
    }));
    item
}

pub fn plugin_confirmation(card: El) -> Option<El> {
    if !overlays::in_status() {
        return Some(card);
    }
    let padding = tokens(layout::dark()).space(Space::Md).px();
    overlays::push(
        col()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .padding(padding)
            .child(
                card.max_w(480.0)
                    .shrink()
                    .min_h(0.0)
                    .scroll(rune::ScrollSpec {
                        stick_bottom: false,
                    }),
            ),
    );
    None
}

/// A compact trigger and, when open, the shared menu outside the scrolling Status pane.
#[allow(clippy::too_many_arguments)]
pub fn plugin_actions<S: 'static>(
    menu_key: String,
    trigger_key: &str,
    label: &str,
    open: bool,
    disabled: bool,
    touch: bool,
    connection: Option<&str>,
    items: Vec<action_menu::Item<S>>,
    change: impl Fn(&mut S, bool, &mut Tx) -> bool + 'static,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    // An installing source may have no native action until it appears in inventory.
    if disabled || items.is_empty() {
        return compact_icon_trigger(&MORE_HORIZONTAL, label, true, false).key(trigger_key);
    }
    let trigger = action_menu::trigger(
        compact_icon_trigger(&MORE_HORIZONTAL, label, false, open)
            .key(trigger_key)
            .has_popup(rune::HasPopup::Menu)
            .controls(&menu_key),
        items.first().map(|item| item.key.clone()),
        items.last().map(|item| item.key.clone()),
        change,
    );
    if !open {
        return trigger;
    }
    let t = tokens(layout::dark());
    let connection = connection.map(|message| {
        text(message)
            .text_role(TextRole::Small)
            .color(t.color("text-muted"))
            .wrap_anywhere()
            .padding(t.space(Space::Xs).px())
            .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
            .border_layout()
    });
    let rows = items.into_iter().map(|item| {
        let row = action_menu::item_row(item.key.clone(), &item);
        if item.disabled {
            row
        } else {
            row.on_press_tx(move |s, tx| (item.on_select)(s, tx))
        }
    });
    overlays::push(action_menu::surface(
        menu_key,
        label,
        trigger_key,
        None,
        touch,
        connection.into_iter().chain(rows),
        close,
    ));
    trigger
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
    fn plugin_menu_scrolls_to_actions_when_the_window_is_short() {
        let mut rt = Runtime::new(
            true,
            |open, cx| {
                layout::render(cx, |_| {
                    let (body, overlays) = collect_overlays(&Hints::default(), || {
                        let items = (0..6)
                            .map(|index| {
                                plugin_action(
                                    &format!("action-{index}"),
                                    "Plugin action",
                                    &MORE_HORIZONTAL,
                                    false,
                                    |open: &mut bool, _| *open = false,
                                )
                            })
                            .collect();
                        col().pt(50.0).child(plugin_actions(
                            "plugin-popup".into(),
                            "trigger",
                            "Actions for example",
                            *open,
                            false,
                            false,
                            None,
                            items,
                            |open, _, _| {
                                *open = true;
                                true
                            },
                            |open, _| *open = false,
                        ))
                    });
                    layout::with_overlays(body, overlays)
                })
            },
            (360.0, 140.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let [x, y, _, h] = rt.presented("plugin-popup").unwrap().0;
        let last = |rt: &Runtime<bool>| rt.presented("action-5").unwrap().0[1];
        let before = last(&rt);
        rt.wheel(x + 20.0, y + h * 0.5, -240.0);
        rt.frame(0.2);
        rt.frame(0.4);
        assert!(rt.state, "a wheel inside the menu keeps it open");
        assert!(last(&rt) < before, "the wheel reveals later actions");
    }

    #[test]
    fn status_panel_controls_expose_accessible_labels_and_roles() {
        let mut rt = Runtime::new(
            false,
            |checked, _| {
                layout::with_appearance(true, || {
                    let trigger =
                        customize_trigger("Customize", false, false, |_: &mut bool, _| {});
                    let tabs = crate::shell::panel_tabs(
                        "Right panel",
                        &["Status", "Files"],
                        0,
                        |_: &mut bool, _, _| {},
                    );
                    col()
                        .w_full()
                        .h_full()
                        .child(right_panel_header(false, true, false, trigger, tabs))
                        .child(token_metrics_row(
                            "chips",
                            [token_metric_chip("Entrée", "669K", "669 000").key("chip-in")],
                        ))
                        .child(
                            success_switch(
                                "Plugin — Global",
                                *checked,
                                false,
                                false,
                                |state: &mut bool| {
                                    *state = !*state;
                                },
                            )
                            .key("green-switch"),
                        )
                })
            },
            (360.0, 180.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let a11y = rt.accessibility_json().to_string();
        assert!(a11y.contains("Entrée: 669 000"));
        assert!(a11y.contains("Plugin — Global"));
        assert!(a11y.contains("Customize"));

        let elements = rt.elements();
        let customize_idx = elements
            .iter()
            .position(|e| e.key.as_deref() == Some("right-panel-customize-toggle"))
            .expect("customize trigger");
        let tab0_idx = elements
            .iter()
            .position(|e| e.key.as_deref() == Some("right-panel-tab-0"))
            .expect("tab 0");
        assert!(
            customize_idx < tab0_idx,
            "customize trigger must precede tabs in element order"
        );
    }

    #[test]
    fn activation_switch_uses_blue_for_integrations_green_for_plugins_and_toggles() {
        let mut rt = Runtime::new(
            true,
            |checked, _| {
                layout::with_appearance(true, || {
                    col()
                        .w_full()
                        .h_full()
                        .child(
                            activation_switch(
                                "Blender — Global",
                                *checked,
                                false,
                                false,
                                SwitchTone::Accent,
                                |state: &mut bool| *state = !*state,
                            )
                            .key("integration-switch"),
                        )
                        .child(
                            activation_switch(
                                "Plugin — Global",
                                *checked,
                                false,
                                false,
                                SwitchTone::Success,
                                |state: &mut bool| *state = !*state,
                            )
                            .key("plugin-switch"),
                        )
                })
            },
            (200.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let thumb_fill = |key: &str| {
            let sw = elements
                .iter()
                .find(|el| el.key.as_deref() == Some(key))
                .expect("switch mounted");
            let prefix = format!("{}/", sw.path);
            elements
                .iter()
                .find(|el| {
                    el.path.starts_with(&prefix)
                        && (el.rect[2] - 14.0).abs() <= 0.5
                        && (el.rect[3] - 14.0).abs() <= 0.5
                })
                .expect("14px thumb")
                .fill
        };
        let accent_thumb = thumb_fill("integration-switch");
        let success_thumb = thumb_fill("plugin-switch");
        assert!(
            accent_thumb.b > accent_thumb.g && accent_thumb.b > accent_thumb.r,
            "ST19: integration switch must be blue: {accent_thumb:?}"
        );
        assert!(
            success_thumb.g > success_thumb.r && success_thumb.g > success_thumb.b,
            "ST19: plain plugin switch must be green: {success_thumb:?}"
        );
        let (x, y) = rt.find("integration-switch").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.02);
        assert!(!rt.state, "clicking activation_switch must toggle state");
    }

    #[test]
    fn status_panel_batch2_rectangular_chips_headers_and_ghost_overflow() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                layout::with_appearance(true, || {
                    col()
                        .w_full()
                        .h_full()
                        .child(status_section_header(
                            "plugins",
                            "Plugins",
                            true,
                            None,
                            None,
                            None,
                            "Reorder Plugins",
                            false,
                            |_: &mut (), _| {},
                            |_: &mut (), _, _| {},
                            |_: &mut (), _, _| {},
                        ))
                        .child(token_metric_chip("Input", "669K", "669,000").key("token-chip"))
                        .child(
                            compact_ghost_icon_button(
                                &MORE_HORIZONTAL,
                                "Details",
                                false,
                                false,
                                |_: &mut (), _| {},
                            )
                            .key("ghost-more"),
                        )
                })
            },
            (360.0, 200.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let chip = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("token-chip"))
            .expect("token chip");
        assert_eq!(chip.radius, tokens(true).length(Length::ChipRadius).px());
        let trigger = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("trigger"))
            .expect("section header trigger");
        assert!(
            trigger.rect[3] >= 36.0,
            "BA36: section header must match Solid ~38-40px height, got {}",
            trigger.rect[3]
        );
        let ghost = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("ghost-more"))
            .expect("ghost overflow trigger");
        assert_eq!(
            ghost.border_color, None,
            "BA26: plugin overflow trigger must be borderless"
        );
    }

    #[test]
    fn status_panel_ba36_ba26_and_mcp_empty_note_parity() {
        let mut rt = Runtime::new(
            (),
            |_, _| {
                layout::with_appearance(true, || {
                    col()
                        .w_full()
                        .h_full()
                        .child(status_section_header(
                            "permissions",
                            "Permissions",
                            true,
                            None,
                            None,
                            None,
                            "Reorder Permissions",
                            false,
                            |_: &mut (), _| {},
                            |_: &mut (), _, _| {},
                            |_: &mut (), _, _| {},
                        ))
                        .child(plugin_control_row(
                            "plugin-anti-slop".into(),
                            "anti-slop",
                            None,
                            "anti-slop plugin",
                            None,
                            None,
                            compact_icon_button(
                                &MORE_HORIZONTAL,
                                "Details",
                                false,
                                false,
                                |_: &mut (), _| {},
                            ),
                            Some(success_switch(
                                "Global",
                                true,
                                false,
                                false,
                                |_: &mut ()| {},
                            )),
                            Some(success_switch(
                                "Project",
                                false,
                                false,
                                false,
                                |_: &mut ()| {},
                            )),
                            None,
                        ))
                        .child(empty_state_note("Aucun serveur MCP détecté.").key("mcp-empty"))
                })
            },
            (320.0, 260.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let elements = rt.elements();
        let t = tokens(true);

        // BA36: Section header title is regular (400) gray (text-secondary).
        let perm_title = elements
            .iter()
            .find(|el| el.text.as_deref() == Some("Permissions"))
            .expect("Permissions section title");
        assert_eq!(
            perm_title.text_color,
            Some(t.color("text-secondary")),
            "BA36: section title must use text-secondary gray"
        );
        assert_eq!(
            perm_title.text_style.as_ref().map(|f| f.weight),
            Some(400.0),
            "BA36: section title must be regular weight (400)"
        );

        // BA26: Plugin row height is 33px and name matches Solid `text-xs font-medium` (11px, 500).
        let plugin_row = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("plugin-anti-slop"))
            .expect("plugin row");
        assert!(
            (plugin_row.rect[3] - 33.0).abs() <= 0.5,
            "BA26: single-line plugin row must measure ~33px tall, got {:?}",
            plugin_row.rect
        );
        let plugin_name = elements
            .iter()
            .find(|el| el.text.as_deref() == Some("anti-slop"))
            .expect("plugin name");
        assert_eq!(
            plugin_name.text_style.as_ref().map(|f| (f.size, f.weight)),
            Some((11.0, 500.0)),
            "BA26: plugin name must match Solid text-xs (11px) font-medium (500)"
        );

        // MCP empty state: flush-left gray italic, no card fill or border.
        let mcp_empty = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("mcp-empty"))
            .expect("mcp empty note");
        assert_eq!(mcp_empty.role, "status");
        assert_eq!(
            mcp_empty.fill.a, 0.0,
            "MCP empty note must have no card fill"
        );
        assert_eq!(
            mcp_empty.border_color, None,
            "MCP empty note must have no border"
        );
        assert_eq!(mcp_empty.rect[0], 0.0, "MCP empty note must sit flush left");
        assert_eq!(mcp_empty.text_color, Some(t.color("text-muted")));
        assert!(
            mcp_empty.opacity < 0.7,
            "MCP empty note must match muted 0.55 opacity"
        );
    }
}
