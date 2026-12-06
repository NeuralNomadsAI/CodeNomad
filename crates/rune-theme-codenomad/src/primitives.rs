//! Internal shared UI primitives reused across theme modules.
use crate::{
    icon_button::{IconButton, IconButtonSurface, IconButtonTemplate},
    layout, tokens,
};
use rune::{Color, El, Icon, Key, KeyEvent, Mods, Spring, TextStyle, Tx, el, icon, row};
use std::rc::Rc;

pub(crate) type TxAction<S> = Rc<dyn Fn(&mut S, &mut Tx)>;

/// Keyboard handler activating a button on unmodified Enter or Space without auto-repeat.
pub(crate) fn enter_or_space_action<S: 'static>(
    action: Rc<impl Fn(&mut S, &mut Tx) + 'static + ?Sized>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s, event, tx| {
        if event.mods != Mods::default() {
            return false;
        }
        let activate = event.key == Key::Enter || matches!(&event.key, Key::Text(ch) if ch == " ");
        if activate {
            if !tx.key_repeat() {
                action(s, tx);
            }
            return true;
        }
        false
    }
}

/// Keyboard handler activating on Enter/Space and optionally dismissing on Escape.
pub(crate) fn enter_space_or_escape_action<S: 'static>(
    action: TxAction<S>,
    close: Option<TxAction<S>>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s, event, tx| {
        if event.mods != Mods::default() {
            return false;
        }
        if event.key == Key::Escape
            && let Some(on_close) = &close
        {
            if !tx.key_repeat() {
                on_close(s, tx);
            }
            return true;
        }
        let activate = event.key == Key::Enter || matches!(&event.key, Key::Text(ch) if ch == " ");
        if activate {
            if !tx.key_repeat() {
                action(s, tx);
            }
            return true;
        }
        false
    }
}

/// Geometry and surface role configuration for a square bordered icon button.
pub(crate) struct BorderedIconButtonSpec {
    pub dark: bool,
    pub side: f32,
    pub glyph_size: f32,
    pub border_width: f32,
    pub idle_fill_role: &'static str,
    pub ink_role: Option<&'static str>,
    pub active: Option<bool>,
    pub disabled: bool,
}

/// Square bordered icon button with shared active-toggle fills, focus ring, and Enter activation.
pub(crate) fn bordered_icon_button<S: 'static>(
    glyph: &'static Icon,
    label: impl Into<String>,
    spec: BorderedIconButtonSpec,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bordered_icon_button_with_mirror(glyph, label, spec, false, press)
}

pub(crate) fn bordered_icon_button_mirrored<S: 'static>(
    glyph: &'static Icon,
    label: impl Into<String>,
    spec: BorderedIconButtonSpec,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    bordered_icon_button_with_mirror(glyph, label, spec, true, press)
}

fn bordered_icon_button_with_mirror<S: 'static>(
    glyph: &'static Icon,
    label: impl Into<String>,
    spec: BorderedIconButtonSpec,
    mirror_in_rtl: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let Some(ink_role) = spec.ink_role else {
        return IconButton::with_template(
            glyph,
            label,
            IconButtonTemplate::from_active(spec.active),
        )
        .size(spec.side)
        .icon_size(spec.glyph_size)
        .surface(IconButtonSurface::Bordered {
            fill_role: spec.idle_fill_role,
            border_width: spec.border_width,
        })
        .disabled(spec.disabled)
        .disabled_opacity(0.55)
        .mirror_in_rtl(mirror_in_rtl)
        .activate_on_space(false)
        .on_press_tx(press)
        .build_for(spec.dark);
    };
    let t = tokens(spec.dark);
    let k = crate::kit(spec.dark);
    let focus_width = t.metric("windowIconFocus", "outlineWidth").px();
    let pressed = spec.active == Some(true) && !spec.disabled;
    let (fill, hover, press_fill) = if pressed {
        let (active_bg, active_hover) = t.icon_toggle_active_fills();
        (active_bg, active_hover, active_hover)
    } else {
        (t.color(spec.idle_fill_role), k.c.hover, k.c.pressed)
    };
    let ink = t.color(ink_role);
    let label = label.into();
    let mut glyph_el = icon(glyph, spec.glyph_size)
        .key("icon")
        .color(ink)
        .a11y_hidden();
    if mirror_in_rtl {
        glyph_el = glyph_el.mirror_in_rtl();
    }
    let mut button = row()
        .size(spec.side, spec.side)
        .center()
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(!spec.disabled)
        .disabled(spec.disabled)
        .fill(fill)
        .border(spec.border_width, t.color("border-base"))
        .border_layout()
        .focus_ring(
            focus_width,
            t.metric("windowIconFocus", "outlineOffset").px(),
            t.color("focus-ring-color"),
        )
        .child(glyph_el);
    if let Some(checked) = spec.active {
        button = button.checked(checked);
    }
    if spec.disabled {
        button.opacity(0.55)
    } else {
        let action: TxAction<S> = Rc::new(press);
        let click = action.clone();
        k.interactive_with(button, hover, press_fill)
            .hover_group_pointer()
            .press_color(ink)
            .on_press_tx(move |s, tx| click(s, tx))
            .on_key(layout::enter_action(action))
    }
}

/// Square control-surface icon button used in settings toolbars and server rows.
pub(crate) fn control_icon_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    side: f32,
    disabled: bool,
    disabled_opacity: f32,
    activate_on_space: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    control_icon_button_with_mirror(
        glyph,
        label,
        side,
        disabled,
        disabled_opacity,
        activate_on_space,
        false,
        press,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn control_icon_button_mirrored<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    side: f32,
    disabled: bool,
    disabled_opacity: f32,
    activate_on_space: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    control_icon_button_with_mirror(
        glyph,
        label,
        side,
        disabled,
        disabled_opacity,
        activate_on_space,
        true,
        press,
    )
}

#[allow(clippy::too_many_arguments)]
fn control_icon_button_with_mirror<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    side: f32,
    disabled: bool,
    disabled_opacity: f32,
    activate_on_space: bool,
    mirror_in_rtl: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::action(glyph, label)
        .size(side)
        .icon_size(16.0)
        .surface(IconButtonSurface::Bordered {
            fill_role: "surface-control",
            border_width: 1.0,
        })
        .disabled(disabled)
        .disabled_opacity(disabled_opacity)
        .mirror_in_rtl(mirror_in_rtl)
        .activate_on_space(activate_on_space)
        .on_press_tx(press)
        .build()
}

/// Shared accessible info-button container used by Settings and Status info tips.
pub(crate) fn info_button_base<S: 'static>(
    label: &str,
    description: &str,
    focus_ring_color: Color,
    content: El,
    action: TxAction<S>,
) -> El {
    let side = if layout::touch_controls() {
        tokens(layout::dark())
            .length(crate::Length::TouchTarget)
            .px()
    } else {
        20.0
    };
    el().role("button")
        .label(label)
        .description(description)
        .focusable(true)
        .size(side, side)
        .center()
        .focus_ring(2.0, 1.0, focus_ring_color)
        .child(content)
        .on_press_tx(move |s, tx| action(s, tx))
}

#[derive(Clone, Copy)]
pub(crate) enum ScrollCornerLayout {
    Centered { width: f32 },
    SplitTowardCenter { width: f32 },
}

/// Shared two-button scroll corner (`first` / `latest`) used by the composer and timeline rail.
#[allow(clippy::too_many_arguments)]
pub(crate) fn scroll_corner<S: 'static>(
    corner_layout: ScrollCornerLayout,
    first_label: &'static str,
    first_reached: bool,
    first_disabled: bool,
    on_first: impl Fn(&mut S, &mut Tx) + 'static,
    latest_label: &'static str,
    latest_reached: bool,
    on_latest: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let kit = &*crate::kit(dark);
    let h = crate::composer::bar_height();
    let disabled_opacity = t.metric("actionMenuDisabled", "opacity").px();
    let total_width = match corner_layout {
        ScrollCornerLayout::Centered { width }
        | ScrollCornerLayout::SplitTowardCenter { width } => width,
    };
    let half = total_width * 0.5;
    let corner_button = |key: &'static str,
                         label: &'static str,
                         glyph: &'static Icon,
                         reached: bool,
                         disabled: bool,
                         is_first: bool,
                         action: TxAction<S>| {
        let click = action.clone();
        let ink = if reached {
            t.color("text-muted")
        } else {
            t.color("accent-primary")
        };
        let glyph_el = icon(glyph, 9.0)
            .color(ink)
            .motion(Spring::NONE)
            .a11y_hidden();
        let mut button = match corner_layout {
            ScrollCornerLayout::Centered { .. } => {
                let (pad_left, pad_right) = if is_first { (0.0, 2.0) } else { (2.0, 0.0) };
                el().key(key)
                    .role("button")
                    .label(label)
                    .help(label)
                    .disabled(disabled)
                    .focusable(!disabled)
                    .w(half)
                    .h(h)
                    .center()
                    .pl(pad_left)
                    .pr(pad_right)
                    .fill(Color::TRANSPARENT)
                    .motion(Spring::NONE)
                    .child(glyph_el)
            }
            ScrollCornerLayout::SplitTowardCenter { .. } => {
                let base = row()
                    .key(key)
                    .role("button")
                    .label(label)
                    .help(label)
                    .disabled(disabled)
                    .focusable(!disabled)
                    .w(half)
                    .h(h)
                    .items_center()
                    .fill(Color::TRANSPARENT)
                    .motion(Spring::NONE)
                    .child(glyph_el);
                if is_first {
                    base.justify_end().pr(2.0)
                } else {
                    base.justify_start().pl(2.0)
                }
            }
        };
        if reached {
            button = button.opacity(0.25);
        } else if disabled {
            button = button.opacity(disabled_opacity);
        } else {
            button = button.hover(t.color("surface-hover-overlay"));
        }
        if !disabled {
            button = button
                .on_press_tx(move |s, tx| click(s, tx))
                .on_key(enter_or_space_action(action));
        }
        button.focus_ring(1.0, -1.0, kit.c.border_focus)
    };
    row()
        .key("composer-scroll-corner")
        .center_y()
        .w(total_width)
        .h(h + 1.0)
        .pt(1.0)
        .fill(t.color("surface-chrome"))
        .border_sides([1.0, 0.0, 0.0, 1.0], t.color("border-divider"))
        .child(corner_button(
            "composer-scroll-first",
            first_label,
            &crate::composer::icons::SCROLL_TO_FIRST,
            first_reached,
            first_disabled,
            true,
            Rc::new(on_first),
        ))
        .child(corner_button(
            "composer-scroll-latest",
            latest_label,
            &crate::composer::icons::SCROLL_TO_LATEST,
            latest_reached,
            false,
            false,
            Rc::new(on_latest),
        ))
}

pub(crate) fn secondary_label_style() -> TextStyle {
    let t = tokens(layout::dark());
    TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-regular").px(),
    )
    .lh(t.metric("secondary", "lineHeight").px())
}

pub(crate) fn secondary_title_style() -> TextStyle {
    let t = tokens(layout::dark());
    TextStyle::new(
        t.number("font-size-sm").px(),
        t.number("font-weight-semibold").px(),
    )
    .lh(t.metric("secondary", "lineHeight").px())
}

pub(crate) fn horizontal_divider() -> El {
    let t = tokens(layout::dark());
    el().w_full().h(1.0).fill(t.color("border-divider"))
}
