//! Horizontal tab-strip overlay scrolling and pointer drag-to-reorder state.
//! Shared by both project tabs and right-panel tabs.
use crate::{
    TextRole, kit,
    layout::{self, DrawnRect},
    tokens,
};
use rune::{El, Icon, Phase, ScrollPos, Tx, WheelEvent};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    rc::Rc,
    sync::Arc,
};

pub const SCROLL_KEY: &str = "project-tabs-scroll";
pub const DROP_INDICATOR_KEY: &str = "project-tabs-drop-indicator";
pub const DRAG_GHOST_KEY: &str = "project-tabs-drag-ghost";

const DRAG_THRESHOLD: f32 = 6.0;
const SCROLL_EPSILON: f32 = 0.5;
const EDGE_AUTOSCROLL_ZONE: f32 = 28.0;
const EDGE_AUTOSCROLL_STEP: f32 = 16.0;
const DROP_INDICATOR_WIDTH: f32 = 2.0;

#[derive(Clone, Debug, PartialEq)]
pub struct DragPreview {
    pub tab_id: String,
    /// Insertion boundary in `0..=tab_count`; `None` when pointing at a no-op slot.
    pub drop_slot: Option<usize>,
    /// Clamped local X offset inside the tab bar for placing the out-of-flow drop indicator.
    pub drop_indicator_left: Option<f32>,
    /// Pointer horizontal position in window coordinates.
    pub pointer_x: f32,
    /// Pointer offset from the dragged tab's leading edge captured on pointer down.
    pub grab_offset_x: f32,
    /// Width of the dragged tab captured on pointer down.
    pub tab_width: f32,
    /// Tab strip container `[left, width]` in window coordinates.
    pub bar_left: f32,
    pub bar_width: f32,
}

impl DragPreview {
    /// Clamped local X offset inside the tab strip container for placing the floating drag ghost.
    pub fn ghost_left(&self) -> f32 {
        let max_left = (self.bar_width - self.tab_width).max(0.0);
        (self.pointer_x - self.grab_offset_x - self.bar_left).clamp(0.0, max_left)
    }
}

#[derive(Clone, Debug)]
struct ActiveDrag {
    tab_id: String,
    activated: bool,
    drop_slot: Option<usize>,
    drop_indicator_left: Option<f32>,
    grab_offset_x: f32,
    pointer: [f32; 2],
    tab_width: f32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TabDragOutcome {
    None,
    Activate(String),
    Reorder {
        from: String,
        target: String,
        after: bool,
    },
}

/// Interactive state for one horizontal tab strip (scroll overflow + drag-reorder).
pub struct TabStripState {
    scroll_key: &'static str,
    live_scroll: Rc<Cell<ScrollPos>>,
    bar_rect: DrawnRect,
    viewport_rect: DrawnRect,
    content_rect: DrawnRect,
    viewport_layout_w: f32,
    content_layout_w: f32,
    tab_rects: RefCell<BTreeMap<String, DrawnRect>>,
    close_rects: RefCell<BTreeMap<String, DrawnRect>>,
    known_offset: f32,
    drag: Option<ActiveDrag>,
    suppress_press: RefCell<Option<String>>,
}

impl Default for TabStripState {
    fn default() -> Self {
        Self::new()
    }
}

impl TabStripState {
    pub fn new() -> Self {
        Self::with_scroll_key(SCROLL_KEY)
    }

    pub fn with_scroll_key(scroll_key: &'static str) -> Self {
        Self {
            scroll_key,
            live_scroll: Rc::new(Cell::new(ScrollPos::default())),
            bar_rect: DrawnRect::new([0.0; 4]),
            viewport_rect: DrawnRect::new([0.0; 4]),
            content_rect: DrawnRect::new([0.0; 4]),
            viewport_layout_w: 0.0,
            content_layout_w: 0.0,
            tab_rects: RefCell::new(BTreeMap::new()),
            close_rects: RefCell::new(BTreeMap::new()),
            known_offset: 0.0,
            drag: None,
            suppress_press: RefCell::new(None),
        }
    }

    pub fn scroll_key(&self) -> &'static str {
        self.scroll_key
    }

    pub fn scroll_offset(&self) -> f32 {
        let live = self.live_scroll.get();
        if live.max[0] > 0.0 || live.viewport[0] > 0.0 {
            live.offset[0]
        } else {
            self.known_offset
        }
    }

    pub fn scroll_max(&self) -> f32 {
        self.effective_scroll().1
    }

    pub fn has_overflow(&self) -> bool {
        self.scroll_max() > SCROLL_EPSILON
    }

    pub(crate) fn live_scroll_handle(&self) -> Rc<Cell<ScrollPos>> {
        self.live_scroll.clone()
    }

    pub(crate) fn bar_rect(&self) -> &DrawnRect {
        &self.bar_rect
    }

    pub(crate) fn viewport_rect(&self) -> &DrawnRect {
        &self.viewport_rect
    }

    pub(crate) fn content_rect(&self) -> &DrawnRect {
        &self.content_rect
    }

    pub(crate) fn tab_rect(&self, id: &str) -> DrawnRect {
        let mut rects = self.tab_rects.borrow_mut();
        rects
            .entry(id.to_owned())
            .or_insert_with(|| DrawnRect::new([0.0; 4]))
            .clone()
    }

    pub(super) fn close_rect(&self, id: &str) -> DrawnRect {
        let mut rects = self.close_rects.borrow_mut();
        rects
            .entry(id.to_owned())
            .or_insert_with(|| DrawnRect::new([0.0; 4]))
            .clone()
    }

    pub(crate) fn retain_tabs(&self, ids: &[&str]) {
        self.tab_rects
            .borrow_mut()
            .retain(|key, _| ids.contains(&key.as_str()));
        self.close_rects
            .borrow_mut()
            .retain(|key, _| ids.contains(&key.as_str()));
    }

    pub fn drag_preview(&self) -> Option<DragPreview> {
        let active = self.drag.as_ref()?;
        let bar = self.bar_rect.get();
        active.activated.then(|| DragPreview {
            tab_id: active.tab_id.clone(),
            drop_slot: active.drop_slot,
            drop_indicator_left: active.drop_indicator_left,
            pointer_x: active.pointer[0],
            grab_offset_x: active.grab_offset_x,
            tab_width: active.tab_width,
            bar_left: bar[0],
            bar_width: bar[2],
        })
    }

    /// Re-evaluates the drag preview against the latest laid-out tab rects (including after any
    /// edge auto-scroll) using the exact same hit-test geometry that `Phase::Up` commits.
    pub fn drag_preview_for(&self, tab_ids: &[String], rtl: bool) -> Option<DragPreview> {
        // Any trailing synchronous click from the previous pointer-up has already fired before the
        // next render; clear stale suppression so later keyboard activations are never swallowed.
        *self.suppress_press.borrow_mut() = None;
        let active = self.drag.as_ref()?;
        if !active.activated {
            return None;
        }
        let bar = self.bar_rect.get();
        let drop_slot = self.resolve_drop_slot(&active.tab_id, active.pointer, tab_ids, rtl);
        let drop_indicator_left =
            drop_slot.and_then(|slot| self.compute_drop_indicator_left(slot, tab_ids, rtl));
        Some(DragPreview {
            tab_id: active.tab_id.clone(),
            drop_slot,
            drop_indicator_left,
            pointer_x: active.pointer[0],
            grab_offset_x: active.grab_offset_x,
            tab_width: active.tab_width,
            bar_left: bar[0],
            bar_width: bar[2],
        })
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.activated)
    }

    pub fn cancel_drag(&mut self) -> bool {
        let had_active = self.drag.as_ref().is_some_and(|d| d.activated);
        self.drag = None;
        *self.suppress_press.borrow_mut() = None;
        had_active
    }

    pub(crate) fn take_suppressed_press(&mut self, id: &str) -> bool {
        let mut slot = self.suppress_press.borrow_mut();
        if slot.as_deref() == Some(id) {
            *slot = None;
            true
        } else {
            false
        }
    }

    fn effective_scroll(&self) -> (f32, f32, f32) {
        let live = self.live_scroll.get();
        let vp_w = if self.viewport_layout_w > 0.0 {
            self.viewport_layout_w
        } else if live.viewport[0] > 0.0 {
            live.viewport[0]
        } else {
            self.viewport_rect.get()[2]
        };
        let ct_w = if self.content_layout_w > 0.0 {
            self.content_layout_w
        } else {
            self.content_rect.get()[2]
        };
        let max_x = if live.max[0] > 0.0 {
            live.max[0]
        } else if vp_w > 0.0 && ct_w > 0.0 {
            (ct_w - vp_w).max(0.0)
        } else {
            0.0
        };
        let offset = if live.max[0] > 0.0 || live.viewport[0] > 0.0 {
            live.offset[0].clamp(0.0, max_x)
        } else {
            self.known_offset.clamp(0.0, max_x)
        };
        (offset, max_x, vp_w)
    }

    pub(crate) fn note_viewport_layout(&mut self, rect: [f32; 4], tx: &mut Tx) -> bool {
        self.viewport_layout_w = rect[2];
        self.sync_scroll(Some(tx))
    }

    pub(crate) fn note_content_layout(&mut self, rect: [f32; 4], rtl: bool, tx: &mut Tx) -> bool {
        self.content_layout_w = rect[2];
        let changed = self.sync_scroll(Some(tx));
        if self.drag.as_ref().is_some_and(|d| d.activated) {
            // Continue edge auto-scrolling while the pointer stays near an overflow edge, and
            // re-run view so drag_preview_for recomputes against fresh post-scroll tab rects.
            let _ = self.step_edge_autoscroll(rtl, tx);
            tx.instant();
            return true;
        }
        changed
    }

    fn step_edge_autoscroll(&mut self, rtl: bool, tx: &mut Tx) -> bool {
        let Some(active) = self.drag.as_ref().filter(|d| d.activated) else {
            return false;
        };
        let point = active.pointer;
        if !self.in_drop_zone(point) {
            return false;
        }
        let vp = self.viewport_rect.get();
        let (offset, max_x, _) = self.effective_scroll();
        if max_x <= SCROLL_EPSILON || vp[2] <= EDGE_AUTOSCROLL_ZONE * 2.0 {
            return false;
        }
        let delta = if point[0] < vp[0] + EDGE_AUTOSCROLL_ZONE {
            Some(if rtl {
                EDGE_AUTOSCROLL_STEP
            } else {
                -EDGE_AUTOSCROLL_STEP
            })
        } else if point[0] > vp[0] + vp[2] - EDGE_AUTOSCROLL_ZONE {
            Some(if rtl {
                -EDGE_AUTOSCROLL_STEP
            } else {
                EDGE_AUTOSCROLL_STEP
            })
        } else {
            None
        };
        let Some(d) = delta else {
            return false;
        };
        let next = (offset + d).clamp(0.0, max_x);
        if (next - offset).abs() <= 0.1 {
            return false;
        }
        tx.scroll_to_instant(self.scroll_key, next, 0.0);
        let mut pos = self.live_scroll.get();
        pos.offset[0] = next;
        pos.max[0] = max_x;
        if pos.viewport[0] <= 0.0 {
            pos.viewport[0] = vp[2];
        }
        self.live_scroll.set(pos);
        self.known_offset = next;
        tx.instant();
        tx.wake_after(std::time::Duration::from_millis(16));
        true
    }

    fn sync_scroll(&mut self, tx: Option<&mut Tx>) -> bool {
        let (offset, max_x, _) = self.effective_scroll();
        self.known_offset = offset;
        if max_x <= SCROLL_EPSILON && self.live_scroll.get().offset[0] > SCROLL_EPSILON {
            if let Some(tx) = tx {
                tx.scroll_to_instant(self.scroll_key, 0.0, 0.0);
            }
            let mut pos = self.live_scroll.get();
            pos.offset[0] = 0.0;
            pos.max[0] = 0.0;
            self.live_scroll.set(pos);
            self.known_offset = 0.0;
            return true;
        }
        false
    }

    /// Clamps stale scroll offsets when content shrinks back to fit.
    pub fn poll_scroll(&mut self, tx: &mut Tx) -> bool {
        let changed = self.sync_scroll(Some(tx));
        if changed {
            tx.instant();
        }
        changed
    }

    /// Converts vertical mouse-wheel movement over an overflowing tab strip into horizontal scroll.
    pub(crate) fn handle_wheel(&mut self, ev: WheelEvent, tx: &mut Tx) -> bool {
        if ev.touch || ev.dx.abs() > ev.dy.abs() || ev.dy == 0.0 {
            return false;
        }
        let (offset, max_x, vp_w) = self.effective_scroll();
        if max_x <= SCROLL_EPSILON {
            return false;
        }
        let next = (offset - ev.dy).clamp(0.0, max_x);
        if (next - offset).abs() > 0.01 {
            tx.scroll_to_instant(self.scroll_key, next, 0.0);
            let mut pos = self.live_scroll.get();
            pos.offset[0] = next;
            pos.max[0] = max_x;
            if pos.viewport[0] <= 0.0 {
                pos.viewport[0] = vp_w;
            }
            self.live_scroll.set(pos);
            self.known_offset = next;
            if self.drag.as_ref().is_some_and(|d| d.activated) {
                tx.instant();
                tx.wake_after(std::time::Duration::ZERO);
            }
        }
        true
    }

    /// Processes a pointer drag gesture on a tab and returns either a sub-threshold click
    /// activation or a completed reorder on drop.
    pub(crate) fn handle_tab_drag(
        &mut self,
        tab_id: &str,
        tab_ids: &[String],
        rtl: bool,
        drag: &mut rune::Drag,
        tx: &mut Tx,
    ) -> TabDragOutcome {
        if tab_ids.len() <= 1 {
            self.drag = None;
            return TabDragOutcome::None;
        }
        let point = drag.window_point();
        match drag.phase {
            Phase::Down => {
                *self.suppress_press.borrow_mut() = None;
                let close_hit = self
                    .close_rects
                    .borrow()
                    .get(tab_id)
                    .is_some_and(|rect| contains(rect.get(), point));
                if close_hit {
                    self.drag = None;
                    tx.live_only();
                    return TabDragOutcome::None;
                }
                let tab_rect = self
                    .tab_rects
                    .borrow()
                    .get(tab_id)
                    .map(DrawnRect::get)
                    .unwrap_or([point[0], 0.0, 120.0, 0.0]);
                let tab_width = tab_rect[2].max(48.0);
                let grab_offset_x = (point[0] - tab_rect[0]).clamp(0.0, tab_width);
                self.drag = Some(ActiveDrag {
                    tab_id: tab_id.to_owned(),
                    activated: false,
                    drop_slot: None,
                    drop_indicator_left: None,
                    grab_offset_x,
                    pointer: point,
                    tab_width,
                });
                tx.live_only();
                TabDragOutcome::None
            }
            Phase::Move => {
                let Some(mut active) = self.drag.clone() else {
                    tx.live_only();
                    return TabDragOutcome::None;
                };
                if active.tab_id != tab_id {
                    self.drag = None;
                    tx.live_only();
                    return TabDragOutcome::None;
                }
                if !tab_ids.iter().any(|id| id == tab_id) {
                    self.drag = None;
                    return TabDragOutcome::None;
                }
                let was_active = active.activated;
                if !active.activated {
                    if drag.dx.hypot(drag.dy) < DRAG_THRESHOLD {
                        tx.live_only();
                        return TabDragOutcome::None;
                    }
                    active.activated = true;
                }

                let prev_slot = active.drop_slot;
                let prev_indicator = active.drop_indicator_left;
                let prev_pointer = active.pointer;
                active.pointer = point;
                active.drop_slot = self.resolve_drop_slot(&active.tab_id, point, tab_ids, rtl);
                active.drop_indicator_left = active
                    .drop_slot
                    .and_then(|slot| self.compute_drop_indicator_left(slot, tab_ids, rtl));
                let moved = (active.pointer[0] - prev_pointer[0]).abs() > 0.5
                    || (active.pointer[1] - prev_pointer[1]).abs() > 0.5;
                let changed = !was_active
                    || active.drop_slot != prev_slot
                    || active.drop_indicator_left != prev_indicator
                    || moved;
                self.drag = Some(active);
                let auto_scrolled = self.step_edge_autoscroll(rtl, tx);
                if changed || auto_scrolled {
                    tx.instant();
                } else {
                    tx.live_only();
                }
                TabDragOutcome::None
            }
            Phase::Up => {
                let Some(active) = self.drag.take() else {
                    tx.live_only();
                    return TabDragOutcome::None;
                };
                if drag.cancelled() {
                    if active.activated {
                        tx.instant();
                    } else {
                        tx.live_only();
                    }
                    return TabDragOutcome::None;
                }
                let origin_hit = self
                    .tab_rects
                    .borrow()
                    .get(&active.tab_id)
                    .is_some_and(|rect| contains(rect.get(), point));
                let close_hit = self
                    .close_rects
                    .borrow()
                    .get(&active.tab_id)
                    .is_some_and(|rect| contains(rect.get(), point));
                if !active.activated {
                    if origin_hit && !close_hit && self.in_drop_zone(point) {
                        // Activate even if pointer jitter exceeded Rune's 4 pt click slop while
                        // staying below DRAG_THRESHOLD, provided release stayed inside the visible
                        // tab viewport; deduplicate any trailing on_press_tx.
                        *self.suppress_press.borrow_mut() = Some(active.tab_id.clone());
                        return TabDragOutcome::Activate(active.tab_id);
                    }
                    tx.live_only();
                    return TabDragOutcome::None;
                }
                tx.instant();
                if origin_hit {
                    // Rune fires the trailing click handler when drag-up lands on the origin.
                    *self.suppress_press.borrow_mut() = Some(active.tab_id.clone());
                }
                let Some(from_idx) = tab_ids.iter().position(|id| id == &active.tab_id) else {
                    return TabDragOutcome::None;
                };
                let Some(slot) = self.resolve_drop_slot(&active.tab_id, point, tab_ids, rtl) else {
                    return TabDragOutcome::None;
                };
                if slot == from_idx || slot == from_idx + 1 {
                    return TabDragOutcome::None;
                }
                let (target_idx, after) = if slot > from_idx + 1 {
                    (slot - 1, true)
                } else {
                    (slot, false)
                };
                let Some(target) = tab_ids.get(target_idx).cloned() else {
                    return TabDragOutcome::None;
                };
                TabDragOutcome::Reorder {
                    from: active.tab_id,
                    target,
                    after,
                }
            }
        }
    }

    fn resolve_drop_slot(
        &self,
        tab_id: &str,
        point: [f32; 2],
        tab_ids: &[String],
        rtl: bool,
    ) -> Option<usize> {
        if !self.in_drop_zone(point) {
            return None;
        }
        let from_idx = tab_ids.iter().position(|id| id == tab_id)?;
        self.compute_drop_slot(point[0], from_idx, tab_ids, rtl)
    }

    fn compute_drop_slot(
        &self,
        px: f32,
        from_idx: usize,
        tab_ids: &[String],
        rtl: bool,
    ) -> Option<usize> {
        let rects = self.tab_rects.borrow();
        let mut measured = Vec::with_capacity(tab_ids.len());
        for (idx, id) in tab_ids.iter().enumerate() {
            if let Some(rect) = rects.get(id).map(DrawnRect::get)
                && rect[2] > 0.0
            {
                measured.push((idx, rect[0] + rect[2] * 0.5));
            }
        }
        if measured.len() < 2 {
            return None;
        }
        let mut slot = measured[0].0;
        for &(idx, cx) in &measured {
            let passed = if rtl { px < cx } else { px > cx };
            if passed {
                slot = idx + 1;
            }
        }
        let slot = slot.min(tab_ids.len());
        (slot != from_idx && slot != from_idx + 1).then_some(slot)
    }

    fn in_drop_zone(&self, [px, py]: [f32; 2]) -> bool {
        let vp = self.viewport_rect.get();
        let rect = if vp[2] > 0.0 && vp[3] > 0.0 {
            vp
        } else {
            self.bar_rect.get()
        };
        rect[2] > 0.0
            && rect[3] > 0.0
            && px >= rect[0]
            && px < rect[0] + rect[2]
            && py >= rect[1]
            && py < rect[1] + rect[3]
    }

    fn compute_drop_indicator_left(
        &self,
        slot: usize,
        tab_ids: &[String],
        rtl: bool,
    ) -> Option<f32> {
        let rects = self.tab_rects.borrow();
        let boundary = if slot < tab_ids.len() {
            if let Some(r) = rects
                .get(&tab_ids[slot])
                .map(DrawnRect::get)
                .filter(|r| r[2] > 0.0)
            {
                if rtl { r[0] + r[2] } else { r[0] }
            } else if slot > 0 {
                let prev = rects
                    .get(&tab_ids[slot - 1])
                    .map(DrawnRect::get)
                    .filter(|r| r[2] > 0.0)?;
                if rtl { prev[0] } else { prev[0] + prev[2] }
            } else {
                return None;
            }
        } else {
            let last = rects
                .get(tab_ids.last()?)
                .map(DrawnRect::get)
                .filter(|r| r[2] > 0.0)?;
            if rtl { last[0] } else { last[0] + last[2] }
        };
        let bar = self.bar_rect.get();
        let vp = self.viewport_rect.get();
        let host = if bar[2] > 0.0 { bar } else { vp };
        let clip = if vp[2] > 0.0 { vp } else { host };
        let min_x = clip[0];
        let max_x = (clip[0] + clip[2] - DROP_INDICATOR_WIDTH).max(min_x);
        let win_x = (boundary - DROP_INDICATOR_WIDTH * 0.5).clamp(min_x, max_x);
        Some(win_x - host[0])
    }
}

pub(crate) fn observe_scroll(
    live: Rc<Cell<ScrollPos>>,
    _wake: Option<Arc<dyn Fn() + Send + Sync>>,
) -> impl Fn(ScrollPos) + 'static {
    move |at| {
        live.set(at);
    }
}

/// Shared transparent overlay horizontal scrollbar drawn over overflowing tab strips without
/// adding vertical height or capturing clicks outside the thumb.
pub(crate) fn overlay_scrollbar_style(dark: bool) -> rune_kit::ScrollBarStyle {
    let k = kit(dark);
    rune_kit::ScrollBarStyle::scroll_view(&k)
        .horizontal()
        .thumb(k.c.border_strong.alpha(0.55))
        .thumb_hover(k.c.border_strong.alpha(0.9))
}

pub(crate) fn drop_indicator(key: &'static str, height: f32, left: f32) -> El {
    let t = tokens(layout::dark());
    rune::el()
        .key(key)
        .pin(Some(left), None, None, Some(0.0))
        .unmirrored()
        .w(DROP_INDICATOR_WIDTH)
        .h(height)
        .fill(t.color("accent-primary"))
        .inert()
        .a11y_hidden()
}

/// Floating lifted tab preview following the pointer during horizontal tab drag.
pub(crate) fn drag_ghost(
    key: &'static str,
    title: &str,
    glyph: Option<&'static Icon>,
    height: f32,
    width: f32,
    left: f32,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let font = t.text(TextRole::Body);
    let ink = t.color("text-primary");
    let mut content = rune::row()
        .w_full()
        .min_w(0.0)
        .items_center()
        .gap(t.metric("tabActive", "columnGap").px());
    if let Some(glyph) = glyph {
        content = content.child(
            rune::icon(glyph, t.metric("tabGlyph", "width").px())
                .color(ink)
                .a11y_hidden(),
        );
    }
    content = content.child(
        rune::text(title)
            .font(font)
            .color(ink)
            .truncate()
            .shrink()
            .min_w(0.0)
            .dir(rune::Direction::Auto),
    );
    let card = rune::row()
        .key(key)
        .pin(Some(left), None, None, Some(0.0))
        .unmirrored()
        .w(width.max(48.0))
        .h(height)
        .px(t.metric("tabActive", "paddingLeft").px())
        .items_center()
        .fill(t.color("surface-overlay"))
        .border(1.0, t.color("accent-primary"))
        .border_layout()
        .opacity(0.94)
        .inert()
        .a11y_hidden()
        .child(content);
    k.elevate(card, &k.elevation.floating)
}

fn contains([x, y, w, h]: [f32; 4], [px, py]: [f32; 2]) -> bool {
    w > 0.0 && h > 0.0 && px >= x && px < x + w && py >= y && py < y + h
}
