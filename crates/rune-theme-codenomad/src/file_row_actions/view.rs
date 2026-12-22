use super::*;
use crate::{
    action_menu,
    icon_button::{ButtonIntent, IconButton},
    icons::MORE_HORIZONTAL as MORE,
};
use rune::El;

fn button<S: 'static>(
    state: &State,
    at: StateAt<S>,
    owner: &str,
    key: String,
    item: Rc<Item<S>>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let hover = state.hovered.as_deref() == Some(key.as_str()) && !item.disabled;
    let focus =
        state.focused.as_deref() == Some(key.as_str()) && state.focus_visible && !item.disabled;
    let active = item.checked == Some(true) && !item.disabled;
    let intent = ButtonIntent::value_toggle(item.checked);
    let alpha = if active || hover || focus {
        1.0
    } else {
        t.metric("fileRowAction", "opacity").px()
    };
    let disabled = item.disabled;
    let glyph = item.icon.clone().map_or_else(rune::el, |glyph| {
        glyph().size(
            t.metric("fileRowActionGlyph", "width").px(),
            t.metric("fileRowActionGlyph", "height").px(),
        )
    });
    let label = item.label.clone();
    let mut builder = IconButton::new(&MORE, &label, intent)
        .custom_glyph(glyph)
        .key(&key)
        .help(&label)
        .dimensions(
            t.metric("fileRowAction", "minWidth").px(),
            t.metric("fileRowAction", "minHeight").px(),
        )
        .disabled(disabled)
        .disabled_opacity(alpha)
        .no_focus_ring()
        .activate_on_space(false);
    if !disabled {
        let action = item.on_select.clone();
        builder = builder.on_press_tx(move |s, tx| action(s, tx));
    }
    let mut e = builder
        .build()
        .padding(t.metric("fileRowAction", "paddingLeft").px())
        .motion(rune::Spring::NONE)
        .focus_ring(
            t.metric("fileRowActionFocus", "outlineWidth").px(),
            t.metric("fileRowActionFocus", "outlineOffset").px(),
            t.color("accent-primary"),
        );
    if !disabled {
        e = e.opacity(alpha);
    }
    if !disabled {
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
fn trigger<S: 'static>(
    state: &State,
    at: StateAt<S>,
    menus: &action_menu::State<S>,
    menu_at: action_menu::StateAt<S>,
    menu: Rc<Menu<S>>,
    open: bool,
    viewport: f32,
) -> (El, Option<El>) {
    let t = tokens(layout::dark());
    let key = &menu.key;
    let trigger_key = format!("{key}:trigger");
    let menu_key = format!("{key}:menu");
    let hover = state.hovered.as_deref() == Some(trigger_key.as_str());
    let focus = state.focused.as_deref() == Some(trigger_key.as_str()) && state.focus_visible;
    let alpha = if open || hover || focus {
        1.0
    } else {
        t.metric("fileRowAction", "opacity").px()
    };
    let hover_owner = key.to_owned();
    let control = action_menu::MenuTrigger::compact(&menu.label)
        .dimensions(
            t.metric("fileRowAction", "minWidth").px(),
            t.metric("fileRowAction", "minHeight").px(),
        )
        .icon_size(t.metric("fileRowActionGlyph", "width").px())
        .no_focus_ring()
        .no_motion()
        .build(open, Some(&menu_key))
        .padding(t.metric("fileRowAction", "paddingLeft").px())
        .opacity(alpha)
        .focus_ring(
            t.metric("fileRowActionFocus", "outlineWidth").px(),
            t.metric("fileRowActionFocus", "outlineOffset").px(),
            t.color("accent-primary"),
        )
        .on_hover_change(move |s, inside, _| {
            if let Some(state) = at(s, &hover_owner) {
                if inside {
                    state.hovered = Some(trigger_key.clone());
                } else if state.hovered.as_deref() == Some(trigger_key.as_str()) {
                    state.hovered = None;
                }
            }
        });
    action_menu::view_el(menus, menu_at, menu, control, viewport)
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
    let has_menu = actions.menu.items.len() >= actions.menu.min_items;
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
    let (secondary, popup) = if compact && has_menu {
        let (control, popup) = trigger(
            state,
            at,
            menus,
            menu_at,
            actions.menu.clone(),
            open,
            viewport,
        );
        (Some(control), popup)
    } else if !compact && !actions.menu.items.is_empty() {
        (
            Some(buttons(&actions.menu.items, "inline").key(format!("{key}:inline"))),
            None,
        )
    } else {
        (None, None)
    };
    let reveal = visibility.coarse_pointer
        || visibility.focus_within
        || open
        || actions.pinned.iter().any(|item| item.checked == Some(true));
    let root =
        crate::list_row::RowActions::new(crate::list_row::RowActionReveal::from_always(reveal))
            .key(format!("{key}:actions"))
            .child(pinned)
            .children(secondary)
            .build()
            .on_background_press(|_: &mut S| {});
    (root, popup)
}
