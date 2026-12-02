use super::{COMPACT_ICON_BTN, MORE_HORIZONTAL, PLUS, SCOPE_COL_WIDTH, overlays};
use crate::{
    Space, TextRole, action_menu, kit,
    layout::{self, Layout, enter_action},
    tokens,
};
use rune::{Cursor, El, Icon, TextStyle, Tx, col, el, icon, row, text};
use std::rc::Rc;

/// Compact 24×24 square icon button matching `.plugin-controls .icon-button-compact`.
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
    let side = if layout::touch_controls() {
        t.length(crate::Length::TouchTarget).px()
    } else {
        COMPACT_ICON_BTN
    };
    let btn = row()
        .size(side, side)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .expanded(expanded)
        .disabled(disabled)
        .focusable(!disabled)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("focus-ring-color"),
        )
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

pub(super) fn compact_ghost_button<S: 'static>(
    glyph: &'static Icon,
    label: &str,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let side = if layout::touch_controls() {
        t.length(crate::Length::TouchTarget).px()
    } else {
        COMPACT_ICON_BTN
    };
    let action = Rc::new(press);
    let on_press = action.clone();
    let mut btn = row()
        .size(side, side)
        .center()
        .role("button")
        .label(label)
        .help(label)
        .disabled(disabled)
        .focusable(!disabled)
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            -1.0,
            t.color("focus-ring-color"),
        )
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

/// Semantic color variant for compact plugin/integration activation switches, matching Solid
/// `PluginActivationSwitch` (`integration ? "primary" : "success"`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchTone {
    /// Recognized integrations use the theme accent (`--accent-primary`, blue).
    Accent,
    /// Plain plugins use the green status-success tint.
    Success,
}

/// Compact rounded activation switch matching Solid `PluginActivationSwitch`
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
    let (sw_w, sw_h) = if layout::touch_controls() {
        let side = t.length(crate::Length::TouchTarget).px();
        (side, side)
    } else {
        (32.0, 20.0)
    };
    let ox = (sw_w - 32.0) * 0.5;
    let oy = (sw_h - 20.0) * 0.5;
    let track = el()
        .w(26.0)
        .h(12.0)
        .radius(6.0)
        .fill(track_bg)
        .pin(Some(ox + 3.0), Some(oy + 4.0), None, None)
        .a11y_hidden();
    let thumb_left = if checked { 16.0 } else { 2.0 };
    let thumb = el()
        .w(14.0)
        .h(14.0)
        .radius(7.0)
        .fill(thumb_bg)
        .pin(Some(ox + thumb_left), Some(oy + 3.0), None, None)
        .a11y_hidden();

    let inactive = disabled || locked;
    let action = Rc::new(move |s: &mut S, _: &mut Tx| toggle(s));
    let on_press = action.clone();
    let mut sw = row()
        .size(sw_w, sw_h)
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

/// Green rounded activation switch delegating to [`activation_switch`].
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

/// Plugins section header row (`[RefreshCw] [+]   GLOBAL   PROJECT`), matching `plugin-controls.css`.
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

/// Tone of the single runtime state line under a plugin/integration row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginStateTone {
    Info,
    Action,
    Warning,
}

/// Solid-faithful plugin row with human display name, optional version, compact `…` menu button,
/// aligned activation switches under GLOBAL/PROJECT, and optional runtime state subtitle underneath.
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
    // Matches Solid `.plugin-control-name` (`text-xs font-medium` -> `--font-size-xs` 11px,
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
