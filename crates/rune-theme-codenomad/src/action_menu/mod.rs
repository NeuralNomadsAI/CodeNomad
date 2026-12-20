//! Shared in-window action menus and `…` overflow triggers.
mod surface;
mod trigger;

pub use rune::Icon as Glyph;
pub use surface::{
    COMPACT_OVERLAY_MIN_WIDTH, HEADER_MIN_WIDTH, SurfaceOptions, WIDE_MIN_WIDTH, controlled_rows,
    controlled_rows_in, item_icon, item_icon_active, item_row, item_row_with, surface,
};
pub use trigger::{MenuTrigger, TriggerSize, trigger_view, wire_trigger};

use rune::{El, HasPopup, Tx};
use std::{collections::HashMap, rc::Rc, time::Duration};

pub type Action<S> = Rc<dyn Fn(&mut S, &mut Tx)>;
pub type Focus<S> = Rc<dyn Fn(&S) -> Option<String>>;
pub type StateAt<S> = fn(&mut S) -> Option<&mut State<S>>;

pub struct Item<S> {
    pub key: String,
    pub label: String,
    pub description: Option<String>,
    pub shortcut: Option<String>,
    pub icon: Option<Rc<dyn Fn() -> El>>,
    pub disabled: bool,
    pub muted_label: bool,
    pub selected: bool,
    pub checked: Option<bool>,
    /// Renders checkable items (`checked: Some(_)`) with `role="menuitemradio"` instead of
    /// `role="menuitemcheckbox"`.
    pub radio: bool,
    pub select_before_close: bool,
    pub focus_after_select: Option<Focus<S>>,
    pub on_select: Action<S>,
    pub on_mouse_enter: Option<Action<S>>,
    pub on_mouse_leave: Option<Action<S>>,
}
impl<S> Item<S> {
    pub fn new(key: &str, label: &str, select: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            description: None,
            shortcut: None,
            icon: None,
            disabled: false,
            muted_label: false,
            selected: false,
            checked: None,
            radio: false,
            select_before_close: false,
            focus_after_select: None,
            on_select: Rc::new(select),
            on_mouse_enter: None,
            on_mouse_leave: None,
        }
    }
}
struct Pending<S> {
    action: Option<Action<S>>,
    restored: Option<Action<S>>,
    focus: Option<Focus<S>>,
    menu: String,
}
struct Open<S> {
    hovered: Option<(String, Option<Action<S>>)>,
    restored: Option<Action<S>>,
}
pub struct State<S> {
    menus: HashMap<String, Open<S>>,
    pending: Vec<Pending<S>>,
}
impl<S> Default for State<S> {
    fn default() -> Self {
        Self {
            menus: HashMap::new(),
            pending: vec![],
        }
    }
}
impl<S> State<S> {
    pub fn is_open(&self, key: &str) -> bool {
        self.menus.contains_key(key)
    }
}
pub struct Menu<S> {
    pub key: String,
    pub label: String,
    pub items: Vec<Rc<Item<S>>>,
    pub min_items: usize,
    pub min_width: Option<f32>,
    pub single_line_labels: bool,
    pub on_open_change: Option<Rc<dyn Fn(&mut S, bool, &mut Tx)>>,
    pub on_focus_restored: Option<Action<S>>,
}
impl<S> Menu<S> {
    pub fn new(key: &str, label: &str, items: Vec<Rc<Item<S>>>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            items,
            min_items: 1,
            min_width: None,
            single_line_labels: false,
            on_open_change: None,
            on_focus_restored: None,
        }
    }
}

fn clear_hover<S>(s: &mut S, at: StateAt<S>, key: &str, tx: &mut Tx) {
    let leave = at(s)
        .and_then(|m| m.menus.get_mut(key))
        .and_then(|m| m.hovered.take())
        .and_then(|(_, leave)| leave);
    if let Some(leave) = leave {
        leave(s, tx);
    }
}
fn open<S>(s: &mut S, at: StateAt<S>, menu: &Menu<S>, tx: &mut Tx) {
    let Some(state) = at(s) else { return };
    if state.is_open(&menu.key) {
        return;
    }
    state.menus.insert(
        menu.key.clone(),
        Open {
            hovered: None,
            restored: menu.on_focus_restored.clone(),
        },
    );
    if let Some(change) = &menu.on_open_change {
        change(s, true, tx);
    }
}
fn unique_items<S>(menu: &Menu<S>) -> Vec<Rc<Item<S>>> {
    let mut items: Vec<Rc<Item<S>>> = vec![];
    for item in &menu.items {
        if let Some(index) = items.iter().position(|old| old.key == item.key) {
            items[index] = item.clone();
        } else {
            items.push(item.clone());
        }
    }
    items
}
fn close<S>(
    s: &mut S,
    at: StateAt<S>,
    menu: &Menu<S>,
    action: Option<Action<S>>,
    focus: Option<Focus<S>>,
    tx: &mut Tx,
) {
    clear_hover(s, at, &menu.key, tx);
    let Some(state) = at(s) else { return };
    if state.menus.remove(&menu.key).is_none() {
        return;
    }
    state.pending.push(Pending {
        action,
        restored: menu.on_focus_restored.clone(),
        focus,
        menu: menu.key.clone(),
    });
    if let Some(change) = &menu.on_open_change {
        change(s, false, tx);
    }
    tx.wake_after(Duration::ZERO);
}
/// Keep State in the application, outside virtualized rows. Poll after input commits;
/// selected callbacks survive item replacement, clear(), and disappearance of their row.
pub fn poll<S>(s: &mut S, at: StateAt<S>, tx: &mut Tx) -> bool {
    let Some(state) = at(s) else { return false };
    let pending = std::mem::take(&mut state.pending);
    let mut delivered = false;
    for mut pending in pending {
        if tx.focused().is_some_and(|key| {
            key == format!("{}:menu", pending.menu)
                || key.starts_with(&format!("{}:item:", pending.menu))
        }) {
            if let Some(state) = at(s) {
                state.pending.push(pending);
            }
            tx.wake_after(Duration::ZERO);
            continue;
        }
        let target = pending.focus.take().and_then(|target| target(s));
        if let Some(target) = target.filter(|_| {
            tx.focused()
                .is_none_or(|key| key == format!("{}:trigger", pending.menu))
        }) {
            tx.return_focus(target, false);
            if let Some(state) = at(s) {
                state.pending.push(pending);
            }
            tx.wake_after(Duration::ZERO);
            delivered = true;
            continue;
        }
        if let Some(action) = pending.action.clone() {
            action(s, tx);
            if pending.restored.is_some() {
                if let Some(state) = at(s) {
                    state.pending.push(Pending {
                        action: None,
                        ..pending
                    });
                    tx.wake_after(Duration::ZERO);
                }
            }
        } else if let Some(restored) = pending.restored {
            restored(s, tx);
        }
        delivered = true;
    }
    delivered
}
/// Release pointer previews when the caller removes a row or its items.
pub fn clear<S>(s: &mut S, at: StateAt<S>, key: &str, tx: &mut Tx) {
    clear_hover(s, at, key, tx);
    if let Some(state) = at(s) {
        if let Some(open) = state.menus.remove(key) {
            state.pending.push(Pending {
                action: None,
                restored: open.restored,
                focus: None,
                menu: key.into(),
            });
            tx.wake_after(Duration::ZERO);
        }
    }
}
/// Synchronize changed items/min_items before publishing the new model.
pub fn sync<S>(s: &mut S, at: StateAt<S>, menu: &Menu<S>, tx: &mut Tx) {
    let Some(open) = at(s).and_then(|state| state.menus.get_mut(&menu.key)) else {
        return;
    };
    open.restored = menu.on_focus_restored.clone();
    let removed = open
        .hovered
        .as_ref()
        .is_some_and(|(key, _)| !menu.items.iter().any(|item| &item.key == key));
    if menu.items.len() < menu.min_items {
        clear(s, at, &menu.key, tx);
    } else if removed {
        clear_hover(s, at, &menu.key, tx);
    }
}

/// Place the optional surface in rune-kit::root's layer. Builds the trigger via [`MenuTrigger`]
/// so disclosure state, `HasPopup::Menu`, `aria-controls`, and open tint stay consistent.
pub fn view<S: 'static>(
    state: &State<S>,
    at: StateAt<S>,
    menu: Rc<Menu<S>>,
    trigger: MenuTrigger,
    viewport_width: f32,
) -> (El, Option<El>) {
    if menu.items.len() < menu.min_items {
        return (rune::el(), None);
    }
    let menu_key = format!("{}:menu", menu.key);
    if trigger.is_disabled() {
        return (
            trigger
                .build(false, Some(&menu_key))
                .key(format!("{}:trigger", menu.key)),
            None,
        );
    }
    let open = state.is_open(&menu.key);
    view_el(
        state,
        at,
        menu,
        trigger.build(open, Some(&menu_key)),
        viewport_width,
    )
}

pub(crate) fn view_el<S: 'static>(
    state: &State<S>,
    at: StateAt<S>,
    menu: Rc<Menu<S>>,
    trigger: El,
    viewport_width: f32,
) -> (El, Option<El>) {
    if menu.items.len() < menu.min_items {
        return (rune::el(), None);
    }
    let open_now = state.is_open(&menu.key);
    let trigger_key = format!("{}:trigger", menu.key);
    let menu_key = format!("{}:menu", menu.key);
    let items = unique_items(&menu);
    let item_key = |item: &Rc<Item<S>>| format!("{}:item:{}", menu.key, item.key);
    let action = menu.clone();
    let control = wire_trigger(
        trigger
            .key(&trigger_key)
            .has_popup(HasPopup::Menu)
            .controls(&menu_key)
            .expanded(open_now),
        items.first().map(item_key),
        items.last().map(item_key),
        move |s, toggle, tx| {
            let Some(state) = at(s) else { return false };
            if toggle && state.is_open(&action.key) {
                close(s, at, &action, None, None, tx);
                false
            } else {
                open(s, at, &action, tx);
                true
            }
        },
    );
    if !open_now {
        return (control, None);
    }
    let single_line = menu.single_line_labels;
    let rows = items.into_iter().map(|item| {
        let key = format!("{}:item:{}", menu.key, item.key);
        let mut row = surface::item_row_in(key, &item, single_line, Some(viewport_width));
        if item.disabled {
            return row;
        }
        let hovered = item.clone();
        let owner = menu.key.clone();
        row = row.on_hover_change(move |s, inside, tx| {
            if inside {
                clear_hover(s, at, &owner, tx);
                if let Some(state) = at(s).and_then(|m| m.menus.get_mut(&owner)) {
                    state.hovered = Some((hovered.key.clone(), hovered.on_mouse_leave.clone()));
                }
                if let Some(enter) = &hovered.on_mouse_enter {
                    enter(s, tx);
                }
            } else if at(s).and_then(|m| m.menus.get(&owner)).is_some_and(|m| {
                m.hovered
                    .as_ref()
                    .is_some_and(|(key, _)| key == &hovered.key)
            }) {
                clear_hover(s, at, &owner, tx);
            }
        });
        let menu = menu.clone();
        row.on_press(move |s: &mut S, tx: &mut rune::Tx| {
            clear_hover(s, at, &menu.key, tx);
            if item.select_before_close {
                if !at(s).is_some_and(|state| state.is_open(&menu.key)) {
                    return;
                }
                (item.on_select)(s, tx);
                tx.return_focus(format!("{}:trigger", menu.key), false);
                close(s, at, &menu, None, item.focus_after_select.clone(), tx);
            } else {
                close(s, at, &menu, Some(item.on_select.clone()), None, tx);
            }
        })
    });
    let dismiss = menu.clone();
    let surface = surface(
        menu_key,
        &menu.label,
        &trigger_key,
        SurfaceOptions {
            viewport_width: Some(viewport_width),
            min_width: menu.min_width,
            ..Default::default()
        },
        rows,
        move |s, tx| close(s, at, &dismiss, None, None, tx),
    );
    (control, Some(surface))
}

#[cfg(test)]
#[path = "../action_menu_tests.rs"]
mod tests;
