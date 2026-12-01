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
use rune_kit::{ControlSize, IconButton, IconButtonVariant};
use std::rc::Rc;

pub(crate) mod overlays;
pub use overlays::{Hints, collect_overlays, info_tip};
mod goal;
pub use goal::{GoalLine, goal_line};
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

pub static PLUGIN_BLOCKS: Icon = Icon {
    name: "lucide-blocks",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><rect x="3" y="3" width="7" height="7"/><rect x="14" y="3" width="7" height="7"/><rect x="3" y="14" width="7" height="7"/><rect x="14" y="14" width="7" height="7"/></g>"#,
};

pub static PLUGIN_PACKAGE: Icon = Icon {
    name: "lucide-package",
    view: 24.0,
    body: r#"<path d="m12 3 9 5v8l-9 5-9-5V8l9-5Zm0 10 9-5m-9 5L3 8m9 5v8m-4.5-15.5 9 5" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/>"#,
};

pub static PLUGIN_APP_WINDOW: Icon = Icon {
    name: "lucide-app-window",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><rect x="2" y="4" width="20" height="16" rx="2"/><path d="M2 9h20M6 6.5h.01M10 6.5h.01"/></g>"#,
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

/// Width of Solid's `.right-panel-customization-popover` (`18rem`).
const CUSTOMIZE_WIDTH: f32 = 288.0;
/// Solid's `.right-panel-customization-row-indent` (`1.5rem`).
const CUSTOMIZE_INDENT: f32 = 24.0;
/// A native checkbox, as Solid's popover shows it.
const CUSTOMIZE_CHECK: f32 = 13.0;

static DISCLOSURE_CLOSED: Icon = Icon {
    name: "disclosure-closed",
    view: 24.0,
    body: r#"<path fill="currentColor" d="M8 5l11 7-11 7z"/>"#,
};

static DISCLOSURE_OPEN: Icon = Icon {
    name: "disclosure-open",
    view: 24.0,
    body: r#"<path fill="currentColor" d="M5 8h14l-7 11z"/>"#,
};

static FILE_ARCHIVE: Icon = Icon {
    name: "lucide-file-archive",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M10 12v-1"/><path d="M10 18v-2"/><path d="M10 7V6"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M15.5 22H18a2 2 0 0 0 2-2V7l-5-5H6a2 2 0 0 0-2 2v16a2 2 0 0 0 .274 1.01"/><circle cx="10" cy="20" r="2"/></g>"#,
};

/// A press handler shared by a button and its Enter key.
pub type Press<S> = Rc<dyn Fn(&mut S, &mut Tx)>;
/// An offered action: its label, whether it is disabled, and what it does.
pub type Offer<'a, S> = (&'a str, bool, Press<S>);
/// Moves a row one step up (-1) or down (1).
pub type Move<S> = Rc<dyn Fn(&mut S, i8, &mut Tx)>;

/// The popover's own text: Solid's `.right-panel-customization-label` (`0.75rem`).
fn customize_font(weight: &str) -> TextStyle {
    TextStyle::new(12.0, tokens(layout::dark()).number(weight).px())
}

fn customize_text(label: &str) -> El {
    text(label)
        .font(customize_font("font-weight-regular"))
        .color(tokens(layout::dark()).color("text-primary"))
        .truncate()
        .shrink()
        .min_w(0.0)
}

/// A paragraph of the Extensions section: it wraps to the popover's width.
fn customize_paragraph(message: &str, color: &str) -> El {
    text(message)
        .font(customize_font("font-weight-regular"))
        .color(tokens(layout::dark()).color(color))
        .wrap()
        .w_full()
        .min_w(0.0)
}

fn customize_check(checked: bool) -> El {
    let dark = layout::dark();
    let k = &*kit(dark);
    // Solid leaves these boxes to the browser: Chromium's own checkbox colours, per scheme.
    let (on, off, edge, tick) = if dark {
        (0x99C8FF, 0x3B3B3B, 0x858585, 0x3B3B3B)
    } else {
        (0x0075FF, 0xFFFFFF, 0x767676, 0xFFFFFF)
    };
    let mut mark = el()
        .size(CUSTOMIZE_CHECK, CUSTOMIZE_CHECK)
        .center()
        .radius(2.0)
        .fill(crate::tool_card::srgb_hex(if checked { on } else { off }))
        .border(
            1.0,
            crate::tool_card::srgb_hex(if checked { on } else { edge }),
        )
        .border_layout()
        .a11y_hidden();
    if checked {
        mark = mark.child(
            icon(k.glyph.check_small, 10.0)
                .color(crate::tool_card::srgb_hex(tick))
                .a11y_hidden(),
        );
    }
    mark
}

/// Solid's `.window-action`: a small bordered text button.
fn customize_action<S: 'static>(
    key: &str,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let action = Rc::new(press);
    let on_press = action.clone();
    let button = row()
        .key(key)
        .min_h(COMPACT_ICON_BTN)
        .center()
        .px(t.space(Space::Sm).px())
        .role("button")
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .border(1.0, t.color("border-base"))
        .border_layout()
        .child(
            text(label)
                .font(TextStyle::new(
                    t.number("font-size-xs").px(),
                    t.number("font-weight-medium").px(),
                ))
                .color(t.color("text-secondary")),
        );
    if disabled {
        return button.opacity(0.5);
    }
    button
        .hover(t.color("surface-hover"))
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
}

/// ST5/ST6: Floating popover for right-panel tabs and Status sections customization, following
/// Solid's `RightPanelCustomizationPopover`: the tab rows, Reset, then the Extensions section.
/// `panel_width` is the right panel's: the popover is `min(18rem, 100% - 1rem)` wide, and it
/// scrolls once it would pass the panel's bottom edge.
pub fn customization_popover<S: 'static>(
    title: &str,
    panel_width: f32,
    rows: impl IntoIterator<Item = El>,
    reset_label: &str,
    on_reset: impl Fn(&mut S, &mut Tx) + 'static,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    extensions: impl IntoIterator<Item = El>,
) -> El {
    let t = tokens(layout::dark());
    let sm = t.space(Space::Sm).px();
    let reset = Rc::new(on_reset);
    let reset_press = reset.clone();
    let reset_btn = row()
        .key("right-panel-customize-reset")
        .w_full()
        .center()
        .mt(sm)
        .px(sm)
        .py(t.space(Space::Xs).px())
        .role("button")
        .label(reset_label)
        .focusable(true)
        .border(1.0, t.color("border-base"))
        .border_layout()
        .hover(t.color("surface-hover"))
        .focus_ring(1.0, -1.0, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| reset_press(s, tx))
        .on_key(enter_action(reset))
        .child(
            text(reset_label)
                .font(customize_font("font-weight-medium"))
                .color(t.color("text-secondary")),
        );
    let popover = col()
        .key("right-panel-customization-popover")
        .role("group")
        .label(title)
        .w_full()
        .shrink()
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .raise()
        .fill(t.color("surface-secondary"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .pad(Space::Sm)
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
        .child(
            col()
                .key("right-panel-customization-grid")
                .w_full()
                .gap(sm)
                .children(rows),
        )
        .child(reset_btn)
        .children(extensions);
    // The room the popover may take, down to the panel's bottom edge: it is as tall as its
    // content until that passes the frame, then it shrinks to the frame and scrolls.
    col()
        .pin(
            Some(sm),
            Some(t.length(Length::PanelHeader).px() + t.space(Space::Xs).px()),
            None,
            Some(sm),
        )
        .w(CUSTOMIZE_WIDTH.min(panel_width - 2.0 * sm).max(0.0))
        .child(popover)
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
    let mut chev = icon(glyph, 14.0).color(t.color("text-muted")).a11y_hidden();
    if directional {
        chev = chev.mirror_in_rtl();
    }
    let action = Rc::new(toggle);
    let on_press = action.clone();
    row()
        .key("right-panel-customize-status-group")
        .w_full()
        .items_center()
        .gap(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .role("button")
        .label(label)
        .expanded(expanded)
        .focusable(true)
        .focus_ring(1.0, 2.0, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
        .child(chev)
        .child(customize_text(label))
}

/// ST6: Checkbox row in customization popover, for a tab or an indented Status section.
/// `locked` keeps the box checked while the row stays focusable; `on_move` reorders the row with
/// the Up and Down keys, as Solid's popover does.
#[allow(clippy::too_many_arguments)]
pub fn customization_item_row<S: 'static>(
    key: String,
    label: &str,
    checked: bool,
    locked: bool,
    disabled: bool,
    indented: bool,
    on_toggle: impl Fn(&mut S, &mut Tx) + 'static,
    on_move: Option<Move<S>>,
) -> El {
    let t = tokens(layout::dark());
    let item = row()
        .key(key)
        .w_full()
        .items_center()
        .gap(t.space(Space::Sm).px())
        .py(t.space(Space::Xs).px())
        .pl(if indented { CUSTOMIZE_INDENT } else { 0.0 })
        .role("checkbox")
        .checked(checked)
        .label(label)
        .disabled(disabled)
        .focusable(!disabled)
        .child(customize_check(checked))
        .child(customize_text(label));
    if disabled {
        return item.opacity(0.55);
    }
    // A locked box cannot be unchecked, yet it keeps the focus: its row still moves.
    let mut item = item.aria_disabled(locked);
    if on_move.is_some() {
        item = item.shortcut_hint("ArrowUp ArrowDown");
    }
    let toggle = Rc::new(on_toggle);
    let press = toggle.clone();
    item.focus_ring(1.0, 2.0, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| {
            if !locked {
                press(s, tx);
            }
        })
        .on_key(move |s: &mut S, key, tx| {
            if key.mods != rune::Mods::default() {
                return false;
            }
            let step = match key.key {
                rune::Key::Up => -1,
                rune::Key::Down => 1,
                _ => 0,
            };
            if step != 0 {
                let Some(on_move) = &on_move else {
                    return false;
                };
                on_move(s, step, tx);
                return true;
            }
            let activate =
                key.key == rune::Key::Enter || matches!(&key.key, rune::Key::Text(ch) if ch == " ");
            if !activate {
                return false;
            }
            if !locked && !tx.key_repeat() {
                toggle(s, tx);
            }
            true
        })
}

/// Solid's `.panel-extension-divider` between Reset and the Extensions section.
pub fn customization_divider() -> El {
    let t = tokens(layout::dark());
    row()
        .key("right-panel-customize-divider")
        .w_full()
        .min_h(1.0)
        .max_h(1.0)
        .my(t.space(Space::Sm).px())
        .fill(t.color("border-divider"))
        .a11y_hidden()
}

/// The Extensions section's summary line, a native disclosure in Solid.
pub fn customization_disclosure<S: 'static>(
    label: &str,
    expanded: bool,
    toggle: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let glyph = if expanded {
        &DISCLOSURE_OPEN
    } else {
        &DISCLOSURE_CLOSED
    };
    let mut marker = icon(glyph, 10.0)
        .color(t.color("text-primary"))
        .a11y_hidden();
    if !expanded {
        marker = marker.mirror_in_rtl();
    }
    let action = Rc::new(toggle);
    let on_press = action.clone();
    row()
        .key("right-panel-customize-extensions")
        .w_full()
        .items_center()
        .gap(t.space(Space::Xs).px())
        .py(t.space(Space::Xs).px())
        .role("button")
        .label(label)
        .expanded(expanded)
        .focusable(true)
        .focus_ring(1.0, 2.0, t.color("focus-ring-color"))
        .on_press_tx(move |s, tx| on_press(s, tx))
        .on_key(enter_action(action))
        .child(marker)
        .child(customize_text(label))
}

/// The Extensions section's search field with its refresh and install-from-file buttons.
/// `install` is `None` where the host cannot read a package file.
pub fn extension_toolbar<S: 'static>(
    search: El,
    refresh_label: &str,
    refreshing: bool,
    on_refresh: impl Fn(&mut S, &mut Tx) + 'static,
    install: Option<Offer<'_, S>>,
) -> El {
    let t = tokens(layout::dark());
    let mut bar = row()
        .key("panel-extension-search-row")
        .w_full()
        .items_center()
        .gap(t.space(Space::Sm).px())
        .mt(t.space(Space::Sm).px())
        .mb(t.space(Space::Sm).px())
        .child(search.grow(1.0).shrink().min_w(0.0))
        .child(
            compact_ghost_icon_button(
                &crate::workspace_tree::icons::REFRESH_CW,
                refresh_label,
                refreshing,
                false,
                on_refresh,
            )
            .key("panel-extension-refresh"),
        );
    if let Some((label, disabled, press)) = install {
        bar = bar.child(
            compact_ghost_icon_button(&FILE_ARCHIVE, label, disabled, false, move |s, tx| {
                press(s, tx)
            })
            .key("panel-extension-zip"),
        );
    }
    bar
}

/// One extension of the Extensions section: its name and version, then what can be done with
/// it. `install` offers the catalogue's package (or its other version), `remove` an installed one.
pub fn extension_row<S: 'static>(
    id: &str,
    name: &str,
    version: &str,
    details: &str,
    install: Option<Offer<'_, S>>,
    remove: Option<Offer<'_, S>>,
    below: Option<El>,
) -> El {
    let t = tokens(layout::dark());
    let mut actions = row().items_center().gap(t.space(Space::Sm).px());
    if let Some((label, disabled, press)) = install {
        actions = actions.child(
            compact_ghost_icon_button(
                &crate::attachment::DOWNLOAD,
                label,
                disabled,
                false,
                move |s, tx| press(s, tx),
            )
            .key("install"),
        );
    }
    if let Some((label, disabled, press)) = remove {
        actions = actions.child(
            compact_ghost_icon_button(&TRASH_2, label, disabled, false, move |s, tx| press(s, tx))
                .key("remove"),
        );
    }
    let title = row()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .items_center()
        .gap(t.space(Space::Xs).px())
        .help(details)
        .child(customize_text(name))
        .child(
            text(version)
                .font(TextStyle::new(
                    t.number("font-size-xs").px(),
                    t.number("font-weight-regular").px(),
                ))
                .color(t.color("text-muted")),
        );
    col()
        .key(format!("panel-extension-{id}"))
        .w_full()
        .role("group")
        .label(name)
        .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-divider"))
        .child(
            row()
                .w_full()
                .min_h(28.0)
                .items_center()
                .gap(t.space(Space::Xs).px())
                .child(title)
                .child(actions),
        )
        .children(below)
}

/// A line of the Extensions section that reports its state: `alert` for a failure.
pub fn extension_note(key: &str, message: &str, alert: bool) -> El {
    customize_paragraph(message, if alert { "text-primary" } else { "text-muted" })
        .key(key)
        .role(if alert { "alert" } else { "status" })
        .my(tokens(layout::dark()).space(Space::Sm).px())
}

/// The question an installed extension's removal asks, inside its row.
pub fn extension_removal<S: 'static>(
    message: &str,
    confirm_label: &str,
    cancel_label: &str,
    busy: bool,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let sm = t.space(Space::Sm).px();
    col()
        .key("removal")
        .w_full()
        .py(sm)
        .gap(sm)
        .child(customize_paragraph(message, "text-primary"))
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(sm)
                .child(customize_action("confirm", confirm_label, busy, on_confirm))
                .child(customize_action("cancel", cancel_label, busy, on_cancel)),
        )
}

/// What an extension asks before it is installed: who made it, each permission it declares,
/// the warning, and the acknowledgement that unlocks the install button. `summary` is a
/// disclosure: open, `details` gives the package's repository and digest under it.
#[allow(clippy::too_many_arguments)]
pub fn extension_review<S: 'static>(
    title: &str,
    summary: &str,
    details: Option<(&str, &str)>,
    on_details: impl Fn(&mut S, &mut Tx) + 'static,
    replacement: Option<&str>,
    permissions_title: &str,
    permissions: &[String],
    warning: &str,
    trust_label: &str,
    trusted: bool,
    confirm_label: &str,
    cancel_label: &str,
    busy: bool,
    on_trust: impl Fn(&mut S, &mut Tx) + 'static,
    on_confirm: impl Fn(&mut S, &mut Tx) + 'static,
    on_cancel: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let sm = t.space(Space::Sm).px();
    let xs = t.space(Space::Xs).px();
    let trust = Rc::new(on_trust);
    let trust_press = trust.clone();
    let details_toggle = Rc::new(on_details);
    let details_press = details_toggle.clone();
    let mut marker = icon(
        if details.is_some() {
            &DISCLOSURE_OPEN
        } else {
            &DISCLOSURE_CLOSED
        },
        10.0,
    )
    .color(t.color("text-muted"))
    .a11y_hidden();
    if details.is_none() {
        marker = marker.mirror_in_rtl();
    }
    let bullets = permissions.iter().enumerate().map(|(index, permission)| {
        row()
            .key(format!("permission-{index}"))
            .w_full()
            .gap(xs)
            .child(
                text("•")
                    .font(customize_font("font-weight-regular"))
                    .color(t.color("text-primary"))
                    .a11y_hidden(),
            )
            .child(
                customize_paragraph(permission, "text-primary")
                    .grow(1.0)
                    .shrink(),
            )
    });
    col()
        .key("panel-extension-review")
        .w_full()
        .mt(sm)
        .gap(sm)
        .child(
            text(title)
                .font(customize_font("font-weight-semibold"))
                .color(t.color("text-primary"))
                .wrap()
                .w_full()
                .min_w(0.0),
        )
        .child(
            row()
                .key("panel-extension-details")
                .w_full()
                .gap(xs)
                .role("button")
                .label(summary)
                .expanded(details.is_some())
                .focusable(true)
                .focus_ring(1.0, 2.0, t.color("focus-ring-color"))
                .on_press_tx(move |s, tx| details_press(s, tx))
                .on_key(enter_action(details_toggle))
                .child(row().min_h(16.0).items_center().child(marker))
                .child(
                    customize_paragraph(summary, "text-muted")
                        .grow(1.0)
                        .shrink(),
                ),
        )
        .children(details.map(|(repository, digest)| {
            col()
                .key("panel-extension-details-body")
                .w_full()
                .gap(xs)
                .child(customize_paragraph(repository, "text-muted").wrap_anywhere())
                .child(
                    text(digest)
                        .font(TextStyle::new(
                            t.number("font-size-xs").px(),
                            t.number("font-weight-regular").px(),
                        ))
                        .color(t.color("text-muted"))
                        .wrap_anywhere()
                        .w_full()
                        .min_w(0.0),
                )
        }))
        .children(replacement.map(|label| customize_paragraph(label, "text-primary")))
        .child(customize_paragraph(permissions_title, "text-primary"))
        .child(col().w_full().gap(xs).pl(xs).children(bullets))
        .child(customize_paragraph(warning, "text-primary"))
        .child(
            row()
                .key("panel-extension-trust")
                .w_full()
                .gap(xs)
                .role("checkbox")
                .checked(trusted)
                .label(trust_label)
                .focusable(true)
                .focus_ring(1.0, 2.0, t.color("focus-ring-color"))
                .on_press_tx(move |s, tx| trust_press(s, tx))
                .on_key(enter_action(trust))
                .child(customize_check(trusted).mt(2.0))
                .child(
                    customize_paragraph(trust_label, "text-primary")
                        .grow(1.0)
                        .shrink(),
                ),
        )
        .child(
            row()
                .w_full()
                .flex_wrap()
                .gap(sm)
                .child(customize_action(
                    "confirm",
                    confirm_label,
                    busy || !trusted,
                    on_confirm,
                ))
                .child(customize_action("cancel", cancel_label, busy, on_cancel)),
        )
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

impl AutomationBadgeTone {
    fn colors(self) -> (&'static str, &'static str) {
        match self {
            Self::Active => ("badge-neutral-bg", "badge-neutral-text"),
            Self::Failed => ("status-error-bg", "status-error-fg"),
            Self::Paused => ("status-starting-bg", "status-starting-fg"),
            Self::Done => ("status-ready-bg", "status-ready-fg"),
        }
    }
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
    let (badge_bg, badge_fg) = tone.colors();
    let badge_font = TextStyle::new(10.0, t.number("font-weight-medium").px());
    let badge = row()
        .key(format!("automation-badge-{id}"))
        .center()
        .px(t.space(Space::Xs).px() + 2.0)
        .py(2.0)
        .radius(t.length(Length::ChipRadius).px())
        .fill(t.color(badge_bg))
        .child(text(status_label).font(badge_font).color(t.color(badge_fg)));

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

pub fn plugin_dialog<S: 'static>(
    key: &str,
    title: &str,
    description: Option<&str>,
    close: Option<El>,
    body: El,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let k = kit(layout::dark());
    let confirming = close.is_none();
    let card = col()
        .key(key)
        .role(if confirming { "alertdialog" } else { "dialog" })
        .label(title)
        .description(description.unwrap_or_default())
        .full_width()
        .max_w(if confirming { 480.0 } else { 544.0 })
        .shrink()
        .min_h(0.0)
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("border-base"))
        .border_layout()
        .modal_tx(true, dismiss)
        .child(
            row()
                .full_width()
                .items_center()
                .pad(Space::Sm)
                .child(
                    text(title)
                        .text_role(TextRole::Title)
                        .role("heading")
                        .grow(1.0)
                        .shrink()
                        .wrap(),
                )
                .children(close),
        )
        .child(
            col()
                .full_width()
                .shrink()
                .min_h(0.0)
                .pad(Space::Md)
                .scroll(rune::ScrollSpec {
                    stick_bottom: false,
                })
                .child(body),
        );
    col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(t.space(Space::Md).px())
        .center()
        .fill(t.color("overlay-scrim"))
        .child(k.elevate(card, &k.elevation.overlay))
}

#[derive(Clone, Copy)]
pub enum PluginMenuTrigger {
    Add,
    Row,
}

/// A compact trigger and, when open, the shared menu outside the scrolling Status pane.
#[allow(clippy::too_many_arguments)]
pub fn plugin_actions<S: 'static>(
    menu_key: String,
    trigger_key: &str,
    label: &str,
    kind: PluginMenuTrigger,
    open: bool,
    disabled: bool,
    touch: bool,
    connection: Option<&str>,
    items: Vec<action_menu::Item<S>>,
    change: impl Fn(&mut S, bool, &mut Tx) -> bool + 'static,
    close: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let (glyph, placement) = match kind {
        PluginMenuTrigger::Add => (&PLUS, rune_kit::Placement::BottomStart),
        PluginMenuTrigger::Row => (&MORE_HORIZONTAL, rune_kit::Placement::BottomEnd),
    };
    if items.is_empty() && connection.is_none() {
        return el();
    }
    if disabled {
        return compact_icon_trigger(glyph, label, true, false).key(trigger_key);
    }
    let trigger = action_menu::trigger(
        compact_icon_trigger(glyph, label, false, open)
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
        row()
            .items_center()
            .separate(Space::Xs)
            .padding(t.space(Space::Xs).px())
            .border_sides([0.0, 0.0, 1.0, 0.0], t.color("border-base"))
            .border_layout()
            .child(
                icon(&crate::settings::INFO_ICON, 14.0)
                    .color(t.color("text-muted"))
                    .a11y_hidden(),
            )
            .child(
                text(message)
                    .text_role(TextRole::Small)
                    .color(t.color("text-muted"))
                    .wrap_anywhere()
                    .shrink(),
            )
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
        placement,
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
                            PluginMenuTrigger::Row,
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
