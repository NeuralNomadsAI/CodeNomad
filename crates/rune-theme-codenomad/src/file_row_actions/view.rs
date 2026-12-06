use super::*;
use crate::{action_menu, icons::MORE_HORIZONTAL as MORE, kit};
use rune::{Color, El};
use rune_kit::{Button, ButtonVariant};

fn button<S: 'static>(
    state: &State,
    at: StateAt<S>,
    owner: &str,
    key: String,
    item: Rc<Item<S>>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let hover = state.hovered.as_deref() == Some(key.as_str()) && !item.disabled;
    let focus =
        state.focused.as_deref() == Some(key.as_str()) && state.focus_visible && !item.disabled;
    let is_toggle = item.checked.is_some();
    let active = item.checked == Some(true) && !item.disabled;
    let (bg, hover_bg, press_bg, rest_ink, lit_ink) = if active {
        let (active_bg, active_hover) = t.icon_toggle_active_fills();
        (
            active_bg,
            active_hover,
            active_hover,
            k.c.icon_base,
            k.c.icon_base,
        )
    } else if is_toggle {
        (
            Color::TRANSPARENT,
            k.c.hover,
            k.c.pressed,
            k.c.icon_muted,
            k.c.icon_accent,
        )
    } else {
        (
            Color::TRANSPARENT,
            k.c.hover,
            k.c.pressed,
            k.c.icon_muted,
            k.c.icon_base,
        )
    };
    let ink = if active || hover || focus {
        lit_ink
    } else {
        rest_ink
    };
    let alpha = if active || hover || focus {
        1.0
    } else {
        t.metric("fileRowAction", "opacity").px()
    };
    let disabled = item.disabled;
    let glyph = item.icon.clone();
    let label = item.label.clone();
    let mut e = Button::new(&label)
        .variant(ButtonVariant::Ghost)
        .label_with(move |_, _| {
            glyph.map_or_else(rune::el, |glyph| {
                let icon_el = glyph()
                    .size(
                        t.metric("fileRowActionGlyph", "width").px(),
                        t.metric("fileRowActionGlyph", "height").px(),
                    )
                    .color(ink);
                if disabled {
                    icon_el
                } else {
                    icon_el.group_color(lit_ink)
                }
            })
        })
        .build(&k)
        .disabled(disabled)
        .key(&key)
        .help(&label)
        .size(
            t.metric("fileRowAction", "minWidth").px(),
            t.metric("fileRowAction", "minHeight").px(),
        )
        .padding(t.metric("fileRowAction", "paddingLeft").px())
        .gap(0.0)
        .radius(0.0)
        .fill(bg)
        .hover(if disabled {
            Color::TRANSPARENT
        } else {
            hover_bg
        })
        .press(if disabled {
            Color::TRANSPARENT
        } else {
            press_bg
        })
        .opacity(alpha)
        .motion(rune::Spring::NONE)
        .focus_ring(
            t.metric("fileRowActionFocus", "outlineWidth").px(),
            t.metric("fileRowActionFocus", "outlineOffset").px(),
            t.color("accent-primary"),
        );
    if let Some(on) = item.checked {
        e = e.checked(on)
    }
    if !disabled {
        let action = item.on_select.clone();
        let enter = action.clone();
        e = e
            .hover_group_pointer()
            .press_color(lit_ink)
            .on_press_tx(move |s, tx| action(s, tx))
            .on_key(move |s: &mut S, event, tx| {
                if event.key != rune::Key::Enter || event.mods != rune::Mods::default() {
                    return false;
                }
                if !tx.key_repeat() {
                    enter(s, tx);
                }
                true
            });
        let owner = owner.to_owned();
        e = e.on_hover_change(move |s, inside, _| {
            if let Some(state) = at(s, &owner) {
                if inside {
                    state.hovered = Some(key.clone())
                } else if state.hovered.as_deref() == Some(key.as_str()) {
                    state.hovered = None
                }
            }
        });
    }
    e
}
pub fn view<S: 'static>(
    state: &State,
    at: StateAt<S>,
    menus: &action_menu::State<S>,
    menu_at: action_menu::StateAt<S>,
    actions: Rc<Actions<S>>,
    visibility: Visibility,
    viewport: f32,
) -> (El, Option<El>) {
    let t = tokens(layout::dark());
    let key = &actions.menu.key;
    let open = menus.is_open(key);
    let compact = state.compact || open;
    let buttons = |items: &[Rc<Item<S>>], kind: &str| {
        rune::row()
            .gap(
                t.metric(
                    "fileRowActions",
                    if kind == "pinned" {
                        "pinnedGap"
                    } else {
                        "inlineGap"
                    },
                )
                .px(),
            )
            .center_y()
            .children(items.iter().map(|item| {
                button(
                    state,
                    at,
                    key,
                    format!("{key}:{kind}:{}", item.key),
                    item.clone(),
                )
            }))
    };
    let pinned = buttons(&actions.pinned, "pinned").key(format!("{key}:pinned"));
    let inline = buttons(&actions.menu.items, "inline").key(format!("{key}:inline"));
    let inline = if compact {
        inline
            .pin(None, Some(0.0), Some(0.0), None)
            .inert()
            .a11y_hidden()
            .opacity(0.0)
    } else {
        inline
    };
    let mut trigger_item = Item::new("trigger", &actions.menu.label, |_, _| {});
    trigger_item.icon = Some(Rc::new(move || {
        rune::icon(&MORE, t.metric("fileRowActionGlyph", "width").px())
    }));
    let trigger = button(
        state,
        at,
        key,
        format!("{key}:trigger"),
        Rc::new(trigger_item),
    );
    let (trigger, popup) =
        action_menu::view(menus, menu_at, actions.menu.clone(), trigger, viewport);
    let has_menu = actions.menu.items.len() >= actions.menu.min_items;
    let trigger = if compact && has_menu {
        trigger
    } else {
        trigger
            .pin(None, Some(0.0), Some(0.0), None)
            .inert()
            .a11y_hidden()
            .opacity(0.0)
    };
    let mut root = rune::row()
        .key(format!("{key}:actions"))
        .gap(t.metric("fileRowActions", "gap").px())
        .center_y()
        .motion(rune::Spring::NONE)
        .on_background_press(|_: &mut S| {})
        .child(pinned)
        .child(inline);
    if has_menu {
        root = root.child(trigger)
    }
    let reveal = visibility.coarse_pointer
        || visibility.focus_within
        || open
        || actions.pinned.iter().any(|item| item.checked == Some(true));
    root = root.group_opacity(if reveal { 1.0 } else { 0.0 }, 1.0);
    (root, popup)
}
