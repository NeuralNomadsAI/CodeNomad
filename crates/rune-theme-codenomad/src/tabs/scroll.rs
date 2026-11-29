//! Horizontal tab-strip scroll controls and pointer drag-to-reorder state.
use crate::{
    Length, catalogue,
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
pub const SCROLL_PREV_KEY: &str = "project-tabs-scroll-prev";
pub const SCROLL_NEXT_KEY: &str = "project-tabs-scroll-next";
pub const DROP_INDICATOR_KEY: &str = "project-tabs-drop-indicator";

const TOUCH_BAR_TARGET: f32 = 44.0;
const DRAG_THRESHOLD: f32 = 6.0;
const SCROLL_EPSILON: f32 = 0.5;
const EDGE_AUTOSCROLL_ZONE: f32 = 28.0;
const EDGE_AUTOSCROLL_STEP: f32 = 16.0;
const DROP_INDICATOR_WIDTH: f32 = 2.0;

// Lucide ChevronLeft, paired with shell::icons::CHEVRON_RIGHT for horizontal tab scrolling.
static CHEVRON_LEFT: Icon = Icon {
    name: "lucide-chevron-left",
    view: 24.0,
    body: r#"<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m15 18-6-6 6-6"/></g>"#,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DragPreview {
    pub tab_id: String,
    /// Insertion boundary in `0..=tab_count`; `None` when pointing at a no-op slot.
    pub drop_slot: Option<usize>,
}

#[derive(Clone, Debug)]
struct ActiveDrag {
    tab_id: String,
    activated: bool,
    drop_slot: Option<usize>,
}

/// Interactive state for one project tab strip (scroll overflow + drag-reorder).
pub struct TabStripState {
    live_scroll: Rc<Cell<ScrollPos>>,
    viewport_rect: DrawnRect,
    content_rect: DrawnRect,
    viewport_layout_w: f32,
    content_layout_w: f32,
    tab_rects: RefCell<BTreeMap<String, DrawnRect>>,
    close_rects: RefCell<BTreeMap<String, DrawnRect>>,
    shown_scroll: (bool, bool),
    rendered_scroll: Cell<(bool, bool)>,
    known_offset: f32,
    scroll_button_width: f32,
    drag: Option<ActiveDrag>,
    suppress_press: Option<String>,
}

impl Default for TabStripState {
    fn default() -> Self {
        Self::new()
    }
}

impl TabStripState {
    pub fn new() -> Self {
        Self {
            live_scroll: Rc::new(Cell::new(ScrollPos::default())),
            viewport_rect: DrawnRect::new([0.0; 4]),
            content_rect: DrawnRect::new([0.0; 4]),
            viewport_layout_w: 0.0,
            content_layout_w: 0.0,
            tab_rects: RefCell::new(BTreeMap::new()),
            close_rects: RefCell::new(BTreeMap::new()),
            shown_scroll: (false, false),
            rendered_scroll: Cell::new((false, false)),
            known_offset: 0.0,
            scroll_button_width: 0.0,
            drag: None,
            suppress_press: None,
        }
    }

    pub fn scroll_visibility(&self) -> (bool, bool) {
        self.shown_scroll
    }

    pub(super) fn note_rendered_scroll(&self, shown: (bool, bool)) {
        self.rendered_scroll.set(shown);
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

    pub(super) fn live_scroll_handle(&self) -> Rc<Cell<ScrollPos>> {
        self.live_scroll.clone()
    }

    pub(super) fn viewport_rect(&self) -> &DrawnRect {
        &self.viewport_rect
    }

    pub(super) fn content_rect(&self) -> &DrawnRect {
        &self.content_rect
    }

    pub(super) fn tab_rect(&self, id: &str) -> DrawnRect {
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

    pub(super) fn retain_tabs(&self, ids: &[&str]) {
        self.tab_rects
            .borrow_mut()
            .retain(|key, _| ids.contains(&key.as_str()));
        self.close_rects
            .borrow_mut()
            .retain(|key, _| ids.contains(&key.as_str()));
    }

    pub fn drag_preview(&self) -> Option<DragPreview> {
        let active = self.drag.as_ref()?;
        active.activated.then(|| DragPreview {
            tab_id: active.tab_id.clone(),
            drop_slot: active.drop_slot,
        })
    }

    pub fn is_dragging(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.activated)
    }

    pub fn cancel_drag(&mut self) -> bool {
        let had_active = self.drag.as_ref().is_some_and(|d| d.activated);
        self.drag = None;
        self.suppress_press = None;
        had_active
    }

    pub(super) fn take_suppressed_press(&mut self, id: &str) -> bool {
        if self.suppress_press.as_deref() == Some(id) {
            self.suppress_press = None;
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

    fn desired_visibility(&self, button_width: f32) -> (bool, bool, f32, f32) {
        let (offset, max_x, vp_w) = self.effective_scroll();
        let ct_w = if self.content_layout_w > 0.0 {
            self.content_layout_w
        } else {
            self.content_rect.get()[2]
        };
        let mounted_buttons = usize::from(self.shown_scroll.0) + usize::from(self.shown_scroll.1);
        let natural_vp = vp_w + (mounted_buttons as f32) * button_width;
        if vp_w > 0.0 && ct_w > 0.0 && ct_w <= natural_vp + SCROLL_EPSILON {
            return (false, false, 0.0, 0.0);
        }
        let can_start = max_x > SCROLL_EPSILON && offset > SCROLL_EPSILON;
        let can_end = max_x > SCROLL_EPSILON && offset + SCROLL_EPSILON < max_x;
        (can_start, can_end, offset, max_x)
    }

    pub(super) fn note_viewport_layout(
        &mut self,
        rect: [f32; 4],
        button_width: f32,
        tx: &mut Tx,
    ) -> bool {
        self.viewport_layout_w = rect[2];
        self.sync_scroll(button_width, Some(tx))
    }

    pub(super) fn note_content_layout(
        &mut self,
        rect: [f32; 4],
        button_width: f32,
        tx: &mut Tx,
    ) -> bool {
        self.content_layout_w = rect[2];
        self.sync_scroll(button_width, Some(tx))
    }

    /// Reconciles scroll chevron visibility from latest layout/scroll readings.
    /// Returns `true` when visibility flipped and a redraw is needed.
    pub(super) fn sync_scroll(&mut self, button_width: f32, tx: Option<&mut Tx>) -> bool {
        self.scroll_button_width = button_width;
        let (can_start, can_end, offset, max_x) = self.desired_visibility(button_width);
        let prev = self.shown_scroll;
        self.shown_scroll = (can_start, can_end);
        self.known_offset = offset;
        let flipped = prev != self.shown_scroll;
        if let Some(tx) = tx {
            if max_x <= SCROLL_EPSILON && self.live_scroll.get().offset[0] > SCROLL_EPSILON {
                tx.scroll_to_instant(SCROLL_KEY, 0.0, 0.0);
                let mut pos = self.live_scroll.get();
                pos.offset[0] = 0.0;
                pos.max[0] = 0.0;
                self.live_scroll.set(pos);
            }
            if flipped {
                tx.instant();
            }
        } else if max_x <= SCROLL_EPSILON && self.live_scroll.get().offset[0] > SCROLL_EPSILON {
            let mut pos = self.live_scroll.get();
            pos.offset[0] = 0.0;
            pos.max[0] = 0.0;
            self.live_scroll.set(pos);
        }
        flipped
    }

    /// Polled on frame ticks so direct scroll/touch/glide transitions update scroll buttons.
    pub fn poll_scroll(&mut self, tx: &mut Tx) -> bool {
        let changed = if self.scroll_button_width <= 0.0 {
            self.shown_scroll != self.rendered_scroll.get()
        } else {
            let flipped = self.sync_scroll(self.scroll_button_width, Some(tx));
            flipped || self.shown_scroll != self.rendered_scroll.get()
        };
        if changed {
            tx.instant();
        }
        changed
    }

    /// Steps horizontal scroll when a scroll chevron button is activated.
    pub(super) fn step_scroll(
        &mut self,
        forward: bool,
        button_width: f32,
        active_id: Option<&str>,
        tx: &mut Tx,
    ) {
        self.scroll_button_width = button_width;
        let (offset, max_x, vp_w) = self.effective_scroll();
        if max_x <= SCROLL_EPSILON {
            self.shown_scroll = (false, false);
            return;
        }
        let step = if vp_w > 0.0 {
            (vp_w * 0.75).max(120.0)
        } else {
            160.0
        };
        let next = if forward {
            (offset + step).min(max_x)
        } else {
            (offset - step).max(0.0)
        };
        tx.scroll_to_instant(SCROLL_KEY, next, 0.0);
        let mut pos = self.live_scroll.get();
        pos.offset[0] = next;
        pos.max[0] = max_x;
        if pos.viewport[0] <= 0.0 {
            pos.viewport[0] = vp_w;
        }
        self.live_scroll.set(pos);
        self.known_offset = next;
        let can_start = next > SCROLL_EPSILON;
        let can_end = next + SCROLL_EPSILON < max_x;
        if self.shown_scroll != (can_start, can_end) {
            tx.instant();
        }
        self.shown_scroll = (can_start, can_end);

        // Preserve keyboard focus if the focused scroll button unmounts at the edge.
        let clicked_key = if forward {
            SCROLL_NEXT_KEY
        } else {
            SCROLL_PREV_KEY
        };
        let still_visible = if forward { can_end } else { can_start };
        if !still_visible && tx.focused() == Some(clicked_key) {
            if forward && can_start {
                tx.focus(SCROLL_PREV_KEY, true);
            } else if !forward && can_end {
                tx.focus(SCROLL_NEXT_KEY, true);
            } else if let Some(active) = active_id {
                tx.focus(format!("t-{active}"), true);
            }
        }
    }

    /// Converts vertical mouse-wheel movement over an overflowing tab strip into horizontal scroll.
    pub(super) fn handle_wheel(&mut self, button_width: f32, ev: WheelEvent, tx: &mut Tx) -> bool {
        if ev.touch || ev.dx.abs() > ev.dy.abs() || ev.dy == 0.0 {
            return false;
        }
        self.scroll_button_width = button_width;
        let (offset, max_x, vp_w) = self.effective_scroll();
        if max_x <= SCROLL_EPSILON {
            return false;
        }
        let next = (offset - ev.dy).clamp(0.0, max_x);
        if (next - offset).abs() > 0.01 {
            tx.scroll_to_instant(SCROLL_KEY, next, 0.0);
            let mut pos = self.live_scroll.get();
            pos.offset[0] = next;
            pos.max[0] = max_x;
            if pos.viewport[0] <= 0.0 {
                pos.viewport[0] = vp_w;
            }
            self.live_scroll.set(pos);
            self.known_offset = next;
            let next_shown = (next > SCROLL_EPSILON, next + SCROLL_EPSILON < max_x);
            if self.shown_scroll != next_shown {
                tx.instant();
            }
            self.shown_scroll = next_shown;
        }
        true
    }

    /// Processes a pointer drag gesture on a tab and returns `(from_id, target_id, after)` on drop.
    pub(super) fn handle_tab_drag(
        &mut self,
        tab_id: &str,
        tab_ids: &[String],
        rtl: bool,
        drag: &mut rune::Drag,
        tx: &mut Tx,
    ) -> Option<(String, String, bool)> {
        if tab_ids.len() <= 1 {
            self.drag = None;
            return None;
        }
        let point = drag.window_point();
        match drag.phase {
            Phase::Down => {
                self.suppress_press = None;
                let close_hit = self
                    .close_rects
                    .borrow()
                    .get(tab_id)
                    .is_some_and(|rect| contains(rect.get(), point));
                if close_hit {
                    self.drag = None;
                    tx.live_only();
                    return None;
                }
                self.drag = Some(ActiveDrag {
                    tab_id: tab_id.to_owned(),
                    activated: false,
                    drop_slot: None,
                });
                tx.live_only();
                None
            }
            Phase::Move => {
                let Some(mut active) = self.drag.clone() else {
                    tx.live_only();
                    return None;
                };
                if active.tab_id != tab_id {
                    self.drag = None;
                    tx.live_only();
                    return None;
                }
                let Some(from_idx) = tab_ids.iter().position(|id| id == tab_id) else {
                    self.drag = None;
                    return None;
                };
                let was_active = active.activated;
                if !active.activated {
                    if drag.dx.hypot(drag.dy) < DRAG_THRESHOLD {
                        tx.live_only();
                        return None;
                    }
                    active.activated = true;
                }

                // Auto-scroll when dragging near the horizontal viewport edges.
                let vp = self.viewport_rect.get();
                let (offset, max_x, _) = self.effective_scroll();
                if max_x > SCROLL_EPSILON && vp[2] > EDGE_AUTOSCROLL_ZONE * 2.0 {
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
                    if let Some(d) = delta {
                        let next = (offset + d).clamp(0.0, max_x);
                        if (next - offset).abs() > 0.1 {
                            tx.scroll_to_instant(SCROLL_KEY, next, 0.0);
                            self.known_offset = next;
                            self.shown_scroll =
                                (next > SCROLL_EPSILON, next + SCROLL_EPSILON < max_x);
                        }
                    }
                }

                let prev_slot = active.drop_slot;
                active.drop_slot = self.compute_drop_slot(point[0], from_idx, tab_ids, rtl);
                let changed = !was_active || active.drop_slot != prev_slot;
                self.drag = Some(active);
                if changed {
                    tx.instant();
                } else {
                    tx.live_only();
                }
                None
            }
            Phase::Up => {
                let Some(active) = self.drag.take() else {
                    tx.live_only();
                    return None;
                };
                if drag.cancelled() || !active.activated {
                    if active.activated {
                        tx.instant();
                    } else {
                        tx.live_only();
                    }
                    return None;
                }
                tx.instant();
                let origin_hit = self
                    .tab_rects
                    .borrow()
                    .get(&active.tab_id)
                    .is_some_and(|rect| contains(rect.get(), point));
                if origin_hit {
                    // Rune fires the trailing click handler when drag-up lands on the origin.
                    self.suppress_press = Some(active.tab_id.clone());
                }
                let from_idx = tab_ids.iter().position(|id| id == &active.tab_id)?;
                let slot = active.drop_slot?;
                if slot == from_idx || slot == from_idx + 1 {
                    return None;
                }
                let (target_idx, after) = if slot > from_idx + 1 {
                    (slot - 1, true)
                } else {
                    (slot, false)
                };
                let target_id = tab_ids.get(target_idx)?.clone();
                Some((active.tab_id, target_id, after))
            }
        }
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
}

pub(super) fn observe_scroll(
    live: Rc<Cell<ScrollPos>>,
    shown: (bool, bool),
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
) -> impl Fn(ScrollPos) + 'static {
    move |at| {
        live.set(at);
        let can_start = at.max[0] > SCROLL_EPSILON && at.offset[0] > SCROLL_EPSILON;
        let can_end = at.max[0] > SCROLL_EPSILON && at.offset[0] + SCROLL_EPSILON < at.max[0];
        if (can_start, can_end) != shown
            && let Some(wake) = &wake
        {
            wake();
        }
    }
}

pub(super) fn scroll_button_width(touch: bool) -> f32 {
    if touch {
        TOUCH_BAR_TARGET
    } else {
        tokens(layout::dark()).length(Length::Control).px()
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn scroll_button<S: 'static>(
    forward: bool,
    rtl: bool,
    touch: bool,
    height: f32,
    locale: &str,
    skip_tab: bool,
    invoke: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let t = tokens(layout::dark());
    let width = scroll_button_width(touch);
    let key = if forward {
        SCROLL_NEXT_KEY
    } else {
        SCROLL_PREV_KEY
    };
    let label = catalogue::message(
        locale,
        if forward {
            "commands.nextInstance.label"
        } else {
            "commands.previousInstance.label"
        },
    )
    .expect("generated tab scroll label");
    let icon = if forward != rtl {
        &crate::shell::icons::CHEVRON_RIGHT
    } else {
        &CHEVRON_LEFT
    };
    let border = t.metric("tabActive", "borderBottomWidth").px();
    let inner_right = forward == rtl;
    let sides = [
        0.0,
        if inner_right { border } else { 0.0 },
        border,
        if inner_right { 0.0 } else { border },
    ];
    let invoke = Rc::new(invoke);
    let press = invoke.clone();
    rune::row()
        .key(key)
        .role("button")
        .focusable(true)
        .tab_index(if skip_tab { -1 } else { 0 })
        .label(label)
        .help(label)
        .size(width, height)
        .center()
        .fill(t.color("new-tab-bg"))
        .hover(t.color("new-tab-hover-bg"))
        .border_sides(sides, t.color("tab-border"))
        .border_layout()
        .focus_ring(
            t.metric("windowIconFocus", "outlineWidth").px(),
            t.metric("button", "borderTopWidth").px(),
            t.color("accent-primary"),
        )
        .on_press_tx(move |s, tx| press(s, tx))
        .on_key(layout::enter_action(invoke))
        .child(
            rune::icon(icon, t.length(Length::Icon).px())
                .color(t.color("new-tab-text"))
                .a11y_hidden(),
        )
}

pub(super) fn drop_indicator(height: f32) -> El {
    let t = tokens(layout::dark());
    rune::el()
        .key(DROP_INDICATOR_KEY)
        .w(DROP_INDICATOR_WIDTH)
        .h(height)
        .fill(t.color("accent-primary"))
        .a11y_hidden()
}

fn contains([x, y, w, h]: [f32; 4], [px, py]: [f32; 2]) -> bool {
    w > 0.0 && h > 0.0 && px >= x && px < x + w && py >= y && py < y + h
}
