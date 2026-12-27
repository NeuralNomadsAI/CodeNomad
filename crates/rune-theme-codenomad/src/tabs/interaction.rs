//! Shared horizontal tab-strip keyboard navigation (`RovingFocus` + `Alt+Shift+Arrow`),
//! pointer drag-handler wiring, and live sibling-slide drag transforms shared by project tabs,
//! right-panel tabs, and vertical status-section reordering.
use super::{
    TabContext,
    scroll::{TabDragOutcome, TabStripState},
};
use rune::{
    Anim, Curve, Direction, Drag, Easing, El, Haptic, ImpactStrength, Key, KeyEvent, Mods, Phase,
    Tx,
};
use rune_kit::{RovingFocus, RovingOutcome};
use std::rc::Rc;

pub const DRAGGED_TAB_OPACITY: f32 = 0.72;
pub const DRAGGED_TAB_PAINT_ORDER: i16 = 20;

const SIBLING_SLIDE_SECS: f32 = 0.14;

fn sibling_slide_anim() -> Anim {
    Curve::tween(SIBLING_SLIDE_SECS, Easing::EASE).into()
}

/// Computes the signed sibling displacement along the reorder axis when dragging `from` toward
/// `target`. Set `reversed` for right-to-left horizontal strips where logical forward points left.
pub(crate) fn sibling_slide_offset(
    index: usize,
    from: usize,
    target: usize,
    extent: f32,
    reversed: bool,
) -> f32 {
    if target > from && index > from && index <= target {
        if reversed { extent } else { -extent }
    } else if target < from && index >= target && index < from {
        if reversed { -extent } else { extent }
    } else {
        0.0
    }
}

/// Applies the shared live horizontal drag-reorder offset, opacity, and paint order to a tab.
pub(crate) fn apply_drag_transform(el: El, dragging: bool, offset_x: f32) -> El {
    drag_transform(el, dragging, offset_x, 0.0)
}

/// Applies the shared live drag-reorder translation, opacity, and paint order along either axis.
pub(crate) fn drag_transform(el: El, dragging: bool, x: f32, y: f32) -> El {
    let mut el = el.offset(x, y).offset_motion(if dragging {
        Anim::INSTANT
    } else {
        sibling_slide_anim()
    });
    if dragging {
        el = el
            .opacity(DRAGGED_TAB_OPACITY)
            .paint_order(DRAGGED_TAB_PAINT_ORDER);
    }
    el
}

/// Shared keyboard action resolved for horizontal tab strips (project tabs and right-panel tabs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabKeyAction {
    None,
    CancelDrag,
    Consume,
    Move {
        from: usize,
        target: usize,
        after: bool,
    },
    Select {
        index: usize,
        focus: bool,
    },
}

/// Resolves horizontal tab-strip keyboard navigation (`RovingFocus`), `Escape` drag cancellation,
/// and `Alt+Shift+Arrow` reordering in both LTR and RTL.
pub(crate) fn resolve_tab_key(
    event: &KeyEvent,
    current: usize,
    count: usize,
    rtl: bool,
    can_reorder: bool,
    activate_enter_space: bool,
) -> TabKeyAction {
    if count == 0 {
        return TabKeyAction::None;
    }
    if event.mods.alt
        && event.mods.shift
        && !event.mods.ctrl
        && !event.mods.cmd
        && !event.mods.logo
        && count > 1
        && can_reorder
        && matches!(event.key, Key::Left | Key::Right)
    {
        let move_forward = (event.key == Key::Right) != rtl;
        return if move_forward && current + 1 < count {
            TabKeyAction::Move {
                from: current,
                target: current + 1,
                after: true,
            }
        } else if !move_forward && current > 0 {
            TabKeyAction::Move {
                from: current,
                target: current - 1,
                after: false,
            }
        } else {
            TabKeyAction::Consume
        };
    }
    if event.mods != Mods::default()
        || matches!(event.key, Key::PageUp | Key::PageDown)
        || (count <= 1 && matches!(event.key, Key::Left | Key::Right))
    {
        return TabKeyAction::None;
    }
    let dir = if rtl { Direction::Rtl } else { Direction::Ltr };
    let mut roving = RovingFocus::horizontal()
        .active(Some(current))
        .type_ahead_enabled(false)
        .space_activates(activate_enter_space);
    match roving.handle_key(event, dir, 0.0, count, |_| "", |_| false) {
        RovingOutcome::Escape => TabKeyAction::CancelDrag,
        RovingOutcome::Moved(index) => TabKeyAction::Select { index, focus: true },
        RovingOutcome::Activate(index) if activate_enter_space => TabKeyAction::Select {
            index,
            focus: false,
        },
        _ => TabKeyAction::None,
    }
}

/// Configuration for the shared horizontal tablist keyboard handler.
pub(crate) struct TabKeyConfig<S> {
    pub ids: Vec<String>,
    pub active_index: usize,
    pub rtl: bool,
    pub scroll_key: &'static str,
    pub key_prefix: &'static str,
    pub close_prefix: Option<&'static str>,
    pub activate_enter_space: bool,
    pub state_mut: Option<fn(&mut S) -> &mut TabStripState>,
    pub can_reorder: bool,
    pub can_select: Option<fn(&S) -> bool>,
    pub on_select: Rc<dyn Fn(&mut S, usize, &str, &mut Tx)>,
    pub on_move: Option<Rc<dyn Fn(&mut S, &str, &str, bool, &mut Tx)>>,
}

/// Attaches a single keyboard handler to a tablist container, resolving the focused tab index
/// from `key_prefix` (and optional `close_prefix`) and dispatching roving selection,
/// `Alt+Shift+Arrow` reordering, and `Escape` drag cancellation.
pub(crate) fn attach_tab_list_keys<S: 'static>(list: El, cfg: TabKeyConfig<S>) -> El {
    list.on_key(move |s: &mut S, event, tx| {
        let current_idx = tx
            .focused()
            .and_then(|key| {
                key.strip_prefix(cfg.key_prefix)
                    .or_else(|| cfg.close_prefix.and_then(|prefix| key.strip_prefix(prefix)))
            })
            .and_then(|id| cfg.ids.iter().position(|entry| entry == id))
            .unwrap_or(cfg.active_index);
        match resolve_tab_key(
            &event,
            current_idx,
            cfg.ids.len(),
            cfg.rtl,
            cfg.can_reorder && cfg.on_move.is_some(),
            cfg.activate_enter_space,
        ) {
            TabKeyAction::None => false,
            TabKeyAction::CancelDrag => {
                if cfg.state_mut.is_some_and(|sm| (sm)(s).cancel_drag()) {
                    tx.instant();
                    true
                } else {
                    false
                }
            }
            TabKeyAction::Consume => {
                if let Some(sm) = cfg.state_mut
                    && cfg.can_reorder
                {
                    (sm)(s).cancel_drag();
                }
                true
            }
            TabKeyAction::Move {
                from,
                target,
                after,
            } => {
                if let Some(ref on_move) = cfg.on_move {
                    if let Some(sm) = cfg.state_mut {
                        (sm)(s).cancel_drag();
                    }
                    let moved_id = &cfg.ids[from];
                    on_move(s, moved_id, &cfg.ids[target], after, tx);
                    let key = format!("{}{moved_id}", cfg.key_prefix);
                    tx.focus(key.clone(), true);
                    tx.scroll_into_view_in(cfg.scroll_key, key);
                }
                true
            }
            TabKeyAction::Select { index, focus } => {
                if cfg.can_select.is_some_and(|can| !can(s)) {
                    return true;
                }
                (cfg.on_select)(s, index, &cfg.ids[index], tx);
                if focus {
                    let key = format!("{}{}", cfg.key_prefix, cfg.ids[index]);
                    tx.focus(key.clone(), true);
                    tx.scroll_into_view_in(cfg.scroll_key, key);
                }
                true
            }
        }
    })
}

pub(crate) type TabDragFn<S> = Rc<dyn Fn(&mut S, &mut Drag, &mut Tx)>;

/// Drags a tab a finger has held. It ticks when the tab is picked up, and expects no press after
/// the release: the next tap is a new one.
pub(crate) fn tab_hold_handler<S: 'static>(
    state_mut: fn(&mut S) -> &mut TabStripState,
    on_drag: TabDragFn<S>,
) -> TabDragFn<S> {
    Rc::new(move |s, drag, tx| {
        let phase = drag.phase;
        on_drag(s, drag, tx);
        if phase == Phase::Down && (state_mut)(s).has_tab() {
            tx.haptic(Haptic::Impact(ImpactStrength::Medium));
        }
        if phase == Phase::Up {
            (state_mut)(s).clear_suppressed_press();
        }
        (state_mut)(s).wake_edge_autoscroll(tx);
    })
}

/// Builds the shared pointer drag-reorder handler for one tab inside a horizontal strip.
/// `on_activate` takes a release that never moved the tab, and where.
#[allow(clippy::too_many_arguments)]
pub(crate) fn tab_drag_handler<S: 'static>(
    state_mut: fn(&mut S) -> &mut TabStripState,
    tab_id: String,
    all_ids: Vec<String>,
    rtl: bool,
    scroll_key: &'static str,
    focus_key: String,
    focus_on_activate: bool,
    on_activate: TabContext<S>,
    on_move: Rc<dyn Fn(&mut S, &str, &str, bool, &mut Tx)>,
) -> TabDragFn<S> {
    Rc::new(move |s: &mut S, drag: &mut Drag, tx: &mut Tx| {
        let [x, y] = drag.window_point();
        match (state_mut)(s).handle_tab_drag(&tab_id, &all_ids, rtl, drag, tx) {
            TabDragOutcome::None => {}
            TabDragOutcome::Activate(id) => {
                on_activate(s, &id, (x, y), tx);
                if focus_on_activate {
                    tx.focus(focus_key.clone(), false);
                }
                tx.scroll_into_view_in(scroll_key, focus_key.clone());
            }
            TabDragOutcome::Reorder {
                from,
                target,
                after,
            } => {
                on_move(s, &from, &target, after, tx);
            }
        }
    })
}
