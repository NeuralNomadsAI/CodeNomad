//! Dedicated recent-project action overflow menu for the Home launcher (A17).
//! Uses a wider single-line menu surface with symmetric vertical padding so long localized
//! labels (e.g. "Renommer l'espace de travail") stay on one line and the bottom item keeps
//! clear breathing room above the border.
use crate::{kit, layout, tokens};
use rune::{El, Tx};
use rune_kit::{Placement, popover};
use std::{collections::HashMap, rc::Rc, time::Duration};

const MENU_MIN_WIDTH: f32 = 264.0;
const MENU_PAD_X: f32 = 6.0;
const MENU_PAD_Y: f32 = 6.0;
const ITEM_MIN_HEIGHT: f32 = 32.0;
const ITEM_PAD_X: f32 = 10.0;
const ITEM_PAD_Y: f32 = 6.0;

pub type Action<S> = Rc<dyn Fn(&mut S, &mut Tx)>;
pub type StateAt<S> = fn(&mut S) -> Option<&mut State<S>>;

pub struct Item<S> {
    pub key: String,
    pub label: String,
    pub icon: Option<Rc<dyn Fn() -> El>>,
    pub disabled: bool,
    pub on_select: Action<S>,
}

impl<S> Item<S> {
    pub fn new(key: &str, label: &str, select: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            icon: None,
            disabled: false,
            on_select: Rc::new(select),
        }
    }
}

struct Pending<S> {
    action: Option<Action<S>>,
    menu: String,
}

pub struct State<S> {
    open: HashMap<String, ()>,
    pending: Vec<Pending<S>>,
}

impl<S> Default for State<S> {
    fn default() -> Self {
        Self {
            open: HashMap::new(),
            pending: Vec::new(),
        }
    }
}

impl<S> State<S> {
    pub fn is_open(&self, key: &str) -> bool {
        self.open.contains_key(key)
    }
}

pub struct Menu<S> {
    pub key: String,
    pub label: String,
    pub items: Vec<Rc<Item<S>>>,
    pub on_open_change: Option<Rc<dyn Fn(&mut S, bool, &mut Tx)>>,
}

impl<S> Menu<S> {
    pub fn new(key: &str, label: &str, items: Vec<Rc<Item<S>>>) -> Self {
        Self {
            key: key.into(),
            label: label.into(),
            items,
            on_open_change: None,
        }
    }
}

fn open<S>(s: &mut S, at: StateAt<S>, menu: &Menu<S>, tx: &mut Tx) {
    let Some(state) = at(s) else { return };
    if state.open.contains_key(&menu.key) {
        return;
    }
    state.open.clear();
    state.open.insert(menu.key.clone(), ());
    if let Some(cb) = &menu.on_open_change {
        cb(s, true, tx);
    }
    tx.instant();
}

fn close<S>(s: &mut S, at: StateAt<S>, menu: &Menu<S>, action: Option<Action<S>>, tx: &mut Tx) {
    let Some(state) = at(s) else { return };
    if state.open.remove(&menu.key).is_none() {
        return;
    }
    if let Some(action) = action {
        state.pending.push(Pending {
            action: Some(action),
            menu: menu.key.clone(),
        });
        tx.wake_after(Duration::ZERO);
    }
    if let Some(cb) = &menu.on_open_change {
        cb(s, false, tx);
    }
    tx.instant();
}

pub fn poll<S>(s: &mut S, at: StateAt<S>, tx: &mut Tx) -> bool {
    let Some(pending) = at(s).map(|state| std::mem::take(&mut state.pending)) else {
        return false;
    };
    if pending.is_empty() {
        return false;
    }
    let mut delivered = false;
    for entry in pending {
        if tx.focus_within(&format!("{}:menu", entry.menu)) {
            if let Some(state) = at(s) {
                state.pending.push(entry);
            }
            tx.wake_after(Duration::ZERO);
            continue;
        }
        if let Some(action) = entry.action {
            action(s, tx);
            delivered = true;
        }
    }
    delivered
}

pub fn clear<S>(s: &mut S, at: StateAt<S>, key: &str, _tx: &mut Tx) {
    if let Some(state) = at(s) {
        state.open.remove(key);
    }
}

pub fn view<S: 'static>(
    state: &State<S>,
    at: StateAt<S>,
    menu: Rc<Menu<S>>,
    trigger: El,
    viewport_width: f32,
) -> (El, Option<El>) {
    if menu.items.is_empty() {
        return (rune::el(), None);
    }
    let t = tokens(layout::dark());
    let k = &*kit(layout::dark());
    let trigger_key = format!("{}:trigger", menu.key);
    let first = menu.items.first().map(|item| item.key.clone());
    let last = menu.items.last().map(|item| item.key.clone());

    let press_menu = menu.clone();
    let press_first = first.clone();
    let key_menu = menu.clone();
    let control = trigger
        .key(trigger_key.clone())
        .label(&menu.label)
        .help(&menu.label)
        .expanded(state.is_open(&menu.key))
        .on_press_tx(move |s, tx| {
            let Some(st) = at(s) else { return };
            if st.is_open(&press_menu.key) {
                close(s, at, &press_menu, None, tx);
            } else {
                open(s, at, &press_menu, tx);
                if (tx.by_keys() || tx.press_point().is_none())
                    && let Some(first_key) = &press_first
                {
                    tx.focus(format!("{}:item:{first_key}", press_menu.key), true);
                }
            }
        })
        .on_key(move |s, event, tx| {
            let target = match event.key {
                rune::Key::Down | rune::Key::Enter => &first,
                rune::Key::Up => &last,
                _ => return false,
            };
            if event.mods != rune::Mods::default() {
                return false;
            }
            open(s, at, &key_menu, tx);
            if let Some(target_key) = target {
                tx.focus(format!("{}:item:{target_key}", key_menu.key), true);
            }
            true
        });

    if !state.is_open(&menu.key) {
        return (control, None);
    }

    let metric = |name| t.metric("actionMenuItem", name).px();
    let icon_w = t.metric("actionMenuIcon", "width").px();
    let icon_h = t.metric("actionMenuIcon", "height").px();
    let item_min_h = metric("minHeight").max(ITEM_MIN_HEIGHT);
    let item_px = metric("paddingLeft").max(ITEM_PAD_X);
    let item_py = metric("paddingTop").max(ITEM_PAD_Y);
    let item_gap = metric("columnGap");
    let item_radius = metric("borderRadius");
    let label_font =
        rune::TextStyle::new(metric("fontSize"), metric("fontWeight")).lh(metric("lineHeight"));

    let rows = menu.items.iter().map(|item| {
        let key = format!("{}:item:{}", menu.key, item.key);
        let mut slot = rune::row().size(icon_w, icon_h).center().a11y_hidden();
        if let Some(icon) = &item.icon {
            slot = slot.child(icon());
        }
        let label = rune::text(&item.label)
            .font(label_font)
            .color(t.color("text-primary"))
            .truncate()
            .shrink()
            .min_w(0.0);
        let row = rune::row()
            .key(key)
            .w_full()
            .min_h(item_min_h)
            .px(item_px)
            .py(item_py)
            .gap(item_gap)
            .items_center()
            .radius(item_radius)
            .role("menuitem")
            .label(&item.label)
            .help(&item.label)
            .aria_disabled(item.disabled)
            .focusable(true)
            .no_focus_ring()
            .focus_highlight(t.color("menu-item-hover-bg"))
            .child(slot)
            .child(label);
        if item.disabled {
            return row.opacity(t.metric("actionMenuDisabled", "opacity").px());
        }
        let select_menu = menu.clone();
        let on_select = item.on_select.clone();
        row.hover(t.color("menu-item-hover-bg"))
            .on_press_tx(move |s, tx| {
                close(s, at, &select_menu, Some(on_select.clone()), tx);
            })
    });

    let inset = t.metric("actionMenu", "viewportInset").px();
    let max_w = (viewport_width - inset).max(0.0);
    let min_w = t
        .metric("actionMenu", "minWidth")
        .px()
        .max(MENU_MIN_WIDTH)
        .min(max_w);
    let pad_x = t.metric("actionMenu", "paddingLeft").px().max(MENU_PAD_X);
    let pad_y = t.metric("actionMenu", "paddingTop").px().max(MENU_PAD_Y);
    let dismiss = menu.clone();
    let surface = rune::col()
        .key(format!("{}:menu", menu.key))
        .role("menu")
        .label(&menu.label)
        .focus_group()
        .focusable(true)
        .tab_index(-1)
        .focus_return(&trigger_key)
        .modal_tx(true, move |s, tx| close(s, at, &dismiss, None, tx))
        .min_w(min_w)
        .max_w(max_w)
        .px(pad_x)
        .py(pad_y)
        .border(
            t.metric("actionMenu", "borderTopWidth").px(),
            t.color("border-base"),
        )
        .border_layout()
        .radius(t.metric("actionMenu", "borderRadius").px())
        .fill(t.color("surface-overlay"))
        .children(rows);
    let surface = k.elevate(surface, &k.elevation.floating);
    let surface = popover::anchored(
        k,
        surface,
        &trigger_key,
        Placement::BottomEnd,
        t.metric("actionMenu", "gutter").px(),
    )
    .transition(rune::Transition::identity())
    .on_key({
        let menu = menu.clone();
        move |s, event, tx| {
            if event.key == rune::Key::Escape && event.mods == rune::Mods::default() {
                close(s, at, &menu, None, tx);
                true
            } else {
                false
            }
        }
    });
    (control, Some(surface))
}
