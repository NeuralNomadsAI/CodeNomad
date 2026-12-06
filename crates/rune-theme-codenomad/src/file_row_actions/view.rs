use super::*;
use crate::{
    action_menu,
    icon_button::{IconButton, IconButtonTemplate},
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
    let template = IconButtonTemplate::from_active(item.checked);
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
    let mut builder = IconButton::with_template(&MORE, &label, template)
        .custom_glyph(glyph)
        .key(&key)
        .help(&label)
        .dimensions(
            t.metric("fileRowAction", "minWidth").px(),
            t.metric("fileRowAction", "minHeight").px(),
        )
        .radius(0.0)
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
        .opacity(alpha)
        .motion(rune::Spring::NONE)
        .focus_ring(
            t.metric("fileRowActionFocus", "outlineWidth").px(),
            t.metric("fileRowActionFocus", "outlineOffset").px(),
            t.color("accent-primary"),
        );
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
