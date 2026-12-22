//! Shared draggable floating-window state and clamping over the application window.
use rune::{El, Phase, Tx};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug)]
pub enum WindowDrag {
    Start,
    Move([f32; 2]),
    End(Option<[f32; 2]>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResizeEdge {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug)]
pub enum WindowResize {
    Start(ResizeEdge),
    Move(ResizeEdge, f32),
    End(ResizeEdge, Option<f32>),
    Reset,
}

#[derive(Clone, Copy, Debug)]
struct LastPin {
    desired: [f32; 2],
    pinned: [f32; 2],
    viewport: [f32; 2],
    fallback_width: f32,
    inset: f32,
}

type ActiveResize = (ResizeEdge, [f32; 2], f32, Option<[f32; 2]>, Option<f32>);

#[derive(Clone, Default)]
pub struct FloatingWindow {
    position: Option<[f32; 2]>,
    width: Option<f32>,
    user_dragged: bool,
    host_origin: [f32; 2],
    viewport: [f32; 2],
    frame: Rc<Cell<[f32; 4]>>,
    last_pin: Rc<Cell<Option<LastPin>>>,
    drag: Option<([f32; 2], Option<[f32; 2]>)>,
    resize: Option<ActiveResize>,
}

fn resolved_width(fallback_width: f32, measured_w: f32) -> f32 {
    if fallback_width.is_finite() && fallback_width > 0.0 {
        fallback_width
    } else {
        measured_w.max(0.0)
    }
}

fn clamp_position(desired: [f32; 2], size: [f32; 2], viewport: [f32; 2], inset: f32) -> [f32; 2] {
    let [vw, vh] = viewport;
    let [w, h] = size;
    let [x, y] = desired;
    if vw <= inset * 2.0 || vh <= inset * 2.0 {
        return [x.max(inset), y.max(inset)];
    }
    let max_x = (vw - w - inset).max(inset);
    let max_y = (vh - h - inset).max(inset);
    [x.clamp(inset, max_x), y.clamp(inset, max_y)]
}

impl FloatingWindow {
    pub fn reset(&mut self) {
        self.position = None;
        self.width = None;
        self.user_dragged = false;
        self.drag = None;
        self.resize = None;
        self.frame.set([0.0; 4]);
        self.last_pin.set(None);
    }

    /// Updates the overlay container's window-relative bounds `[x, y, width, height]`.
    /// Returns `true` when the container's origin or size changed noticeably.
    pub fn set_host_bounds(&mut self, bounds: [f32; 4]) -> bool {
        if !bounds.iter().all(|v| v.is_finite()) {
            return false;
        }
        let next_origin = [bounds[0], bounds[1]];
        let next_viewport = [bounds[2], bounds[3]];
        let changed = (self.host_origin[0] - next_origin[0]).abs() > 0.5
            || (self.host_origin[1] - next_origin[1]).abs() > 0.5
            || (self.viewport[0] - next_viewport[0]).abs() > 0.5
            || (self.viewport[1] - next_viewport[1]).abs() > 0.5;
        if changed {
            self.host_origin = next_origin;
            self.viewport = next_viewport;
        }
        changed
    }

    pub fn viewport(&self) -> [f32; 2] {
        self.viewport
    }

    #[cfg(test)]
    pub(crate) fn position(&self) -> Option<[f32; 2]> {
        self.position
    }

    fn start_position(&self, fallback: [f32; 2]) -> [f32; 2] {
        let [fx, fy, fw, _] = self.frame.get();
        if fw > 0.0 {
            let [ox, oy] = self.host_origin;
            [fx - ox, fy - oy]
        } else {
            self.last_pin
                .get()
                .map(|pin| pin.pinned)
                .or(self.position)
                .unwrap_or(fallback)
        }
    }

    pub fn track_frame<S: 'static>(&self, element: El) -> El {
        let frame = self.frame.clone();
        let last_pin = self.last_pin.clone();
        element.on_layout_tx(move |_: &mut S, rect, tx| {
            frame.set(rect);
            let needs_reclamp = last_pin.get().is_some_and(|pin| {
                let w = resolved_width(pin.fallback_width, rect[2]);
                let h = rect[3].max(0.0);
                let reclamped = clamp_position(pin.desired, [w, h], pin.viewport, pin.inset);
                (reclamped[0] - pin.pinned[0]).abs() > 0.5
                    || (reclamped[1] - pin.pinned[1]).abs() > 0.5
            });
            if needs_reclamp {
                tx.instant();
            } else {
                tx.live_only();
            }
        })
    }

    pub fn drag(&mut self, gesture: WindowDrag, tx: &mut Tx) {
        match gesture {
            WindowDrag::Start => {
                let start = self.start_position([0.0, 0.0]);
                self.drag = Some((start, self.position));
                tx.live_only();
            }
            WindowDrag::Move([dx, dy]) => {
                let Some(([x, y], _)) = self.drag else {
                    tx.live_only();
                    return;
                };
                if !dx.is_finite() || !dy.is_finite() {
                    tx.live_only();
                    return;
                }
                let next = Some([x + dx, y + dy]);
                if self.position == next {
                    tx.live_only();
                } else {
                    self.position = next;
                    tx.instant();
                }
            }
            WindowDrag::End(at) => {
                let Some(([x, y], original)) = self.drag.take() else {
                    tx.live_only();
                    return;
                };
                let committed = at.filter(|[dx, dy]| {
                    dx.is_finite() && dy.is_finite() && (*dx != 0.0 || *dy != 0.0)
                });
                let next = committed
                    .map(|[dx, dy]| {
                        let raw = [x + dx, y + dy];
                        if let Some(pin) = self.last_pin.get() {
                            let [_, _, fw, fh] = self.frame.get();
                            let w = resolved_width(pin.fallback_width, fw);
                            clamp_position(raw, [w, fh.max(0.0)], pin.viewport, pin.inset)
                        } else {
                            raw
                        }
                    })
                    .or(original);
                if committed.is_some() {
                    self.user_dragged = true;
                }
                if self.position == next {
                    tx.live_only();
                } else {
                    self.position = next;
                    tx.instant();
                }
            }
        }
    }

    /// Resolves width clamped within `[min_width, max_width]` and the available viewport width.
    pub fn width_in(
        &self,
        default_width: f32,
        min_width: f32,
        max_width: f32,
        viewport_w: f32,
        inset: f32,
    ) -> f32 {
        let bound_max = (viewport_w - inset * 2.0).max(0.0).min(max_width);
        let bound_min = min_width.min(bound_max);
        self.width
            .unwrap_or(default_width)
            .clamp(bound_min, bound_max)
    }

    pub fn resize_width(
        &mut self,
        gesture: WindowResize,
        default_width: f32,
        min_width: f32,
        max_width: f32,
        inset: f32,
        tx: &mut Tx,
    ) {
        let resolve = |edge: ResizeEdge, start_pos: [f32; 2], start_w: f32, dx: f32, vw: f32| {
            let vw = if vw > inset * 2.0 {
                vw
            } else {
                start_pos[0] + start_w + inset
            };
            let bound_max = (vw - inset * 2.0).max(0.0).min(max_width);
            let bound_min = min_width.min(bound_max);
            match edge {
                ResizeEdge::Right => {
                    let edge_max = (vw - inset - start_pos[0]).max(bound_min).min(bound_max);
                    let next_w = (start_w + dx).clamp(bound_min, edge_max);
                    (start_pos, next_w)
                }
                ResizeEdge::Left => {
                    let right = start_pos[0] + start_w;
                    let edge_max = (right - inset).max(bound_min).min(bound_max);
                    let next_w = (start_w - dx).clamp(bound_min, edge_max);
                    ([right - next_w, start_pos[1]], next_w)
                }
            }
        };
        let current_viewport_w = || {
            if self.viewport[0] > 0.0 {
                self.viewport[0]
            } else {
                self.last_pin.get().map(|p| p.viewport[0]).unwrap_or(0.0)
            }
        };
        match gesture {
            WindowResize::Start(edge) => {
                let start_pos = self.start_position([inset, inset]);
                let [_, _, fw, _] = self.frame.get();
                let start_w = if fw > 0.0 {
                    fw
                } else {
                    self.width.unwrap_or(default_width)
                };
                self.resize = Some((edge, start_pos, start_w, self.position, self.width));
                tx.live_only();
            }
            WindowResize::Move(_, dx) => {
                let Some((active_edge, start_pos, start_w, _, _)) = self.resize else {
                    tx.live_only();
                    return;
                };
                if !dx.is_finite() {
                    tx.live_only();
                    return;
                }
                let (next_pos, next_w) =
                    resolve(active_edge, start_pos, start_w, dx, current_viewport_w());
                let next_pos = Some(next_pos);
                let next_w = Some(next_w);
                if self.position == next_pos && self.width == next_w {
                    tx.live_only();
                } else {
                    self.position = next_pos;
                    self.width = next_w;
                    tx.instant();
                }
            }
            WindowResize::End(_, at) => {
                let Some((active_edge, start_pos, start_w, orig_pos, orig_w)) = self.resize.take()
                else {
                    tx.live_only();
                    return;
                };
                let (next_pos, next_w) = match at {
                    Some(dx) if dx.is_finite() && dx != 0.0 => {
                        let (pos, w) =
                            resolve(active_edge, start_pos, start_w, dx, current_viewport_w());
                        (Some(pos), Some(w))
                    }
                    _ => (orig_pos, orig_w),
                };
                if self.position == next_pos && self.width == next_w {
                    tx.live_only();
                } else {
                    self.position = next_pos;
                    self.width = next_w;
                    tx.instant();
                }
            }
            WindowResize::Reset => {
                self.resize = None;
                let cleared_width = self.width.take().is_some();
                let cleared_pos = !self.user_dragged && self.position.take().is_some();
                if cleared_width || cleared_pos {
                    tx.instant();
                } else {
                    tx.live_only();
                }
            }
        }
    }

    /// Resolves `[left, top]` clamped strictly within `[inset, viewport - size - inset]`.
    pub fn pin_in(
        &self,
        default_pos: [f32; 2],
        viewport: [f32; 2],
        fallback_width: f32,
        inset: f32,
    ) -> [f32; 2] {
        let [_, _, measured_w, measured_h] = self.frame.get();
        let w = resolved_width(fallback_width, measured_w);
        let h = measured_h.max(0.0);
        let desired = self.position.unwrap_or(default_pos);
        let pinned = clamp_position(desired, [w, h], viewport, inset);
        self.last_pin.set(Some(LastPin {
            desired,
            pinned,
            viewport,
            fallback_width,
            inset,
        }));
        pinned
    }
}

/// Turns a header/toolbar element into a pointer/touch drag handle for a floating window.
pub fn drag_surface<S: 'static>(
    element: El,
    on_drag: impl Fn(&mut S, WindowDrag, &mut Tx) + 'static,
) -> El {
    element
        .cursor(rune::Cursor::Grab)
        .preserve_focus_on_press(true)
        .touch_drags_at_once()
        .on_drag(move |s, gesture, tx| {
            let at = [gesture.dx, gesture.dy];
            let event = match gesture.phase {
                Phase::Down => WindowDrag::Start,
                Phase::Move => WindowDrag::Move(at),
                Phase::Up => WindowDrag::End((!gesture.cancelled()).then_some(at)),
            };
            on_drag(s, event, tx)
        })
}

/// Thin pointer/touch edge handle for widening or narrowing a desktop floating window.
/// Sized to `4 px` so it stays strictly outside the `4..8 px` inner hover-scrollbar thumb band.
pub fn horizontal_resize_handle<S: 'static>(
    key: &'static str,
    edge: ResizeEdge,
    on_resize: impl Fn(&mut S, WindowResize, &mut Tx) + Clone + 'static,
) -> El {
    let on_reset = on_resize.clone();
    let base = rune::el()
        .key(key)
        .w(4.0)
        .a11y_hidden()
        .cursor(rune::Cursor::ResizeColumn)
        .preserve_focus_on_press(true)
        .touch_drags_at_once()
        .on_drag(move |s, gesture, tx| {
            let event = match gesture.phase {
                Phase::Down => WindowResize::Start(edge),
                Phase::Move => WindowResize::Move(edge, gesture.dx),
                Phase::Up => WindowResize::End(edge, (!gesture.cancelled()).then_some(gesture.dx)),
            };
            on_resize(s, event, tx)
        })
        .on_double_press(move |s: &mut S, tx: &mut Tx| on_reset(s, WindowResize::Reset, tx));
    match edge {
        ResizeEdge::Left => base.pin(Some(0.0), Some(0.0), None, Some(0.0)).unmirrored(),
        ResizeEdge::Right => base.pin(None, Some(0.0), Some(0.0), Some(0.0)).unmirrored(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout;
    use rune::{Cx, Env, Runtime, col, el, row};

    struct TestState {
        floating: FloatingWindow,
        panel_h: f32,
        clicks: usize,
        offset: [f32; 2],
        rtl: bool,
    }

    fn test_view(s: &TestState, _cx: &mut Cx<TestState>) -> El {
        let vw = 400.0;
        let vh = 400.0;
        let inset = 12.0;
        let [left, top] = s.floating.pin_in([20.0, 20.0], [vw, vh], 200.0, inset);
        let handle = drag_surface(
            row().key("drag-handle").w(200.0).h(24.0),
            |s: &mut TestState, gesture, tx| s.floating.drag(gesture, tx),
        );
        let btn = el()
            .key("inner-btn")
            .w(80.0)
            .h(24.0)
            .focusable(true)
            .on_press(|s: &mut TestState| s.clicks += 1);
        let panel = s.floating.track_frame::<TestState>(
            col()
                .key("floating-panel")
                .w(200.0)
                .h(s.panel_h)
                .child(handle)
                .child(btn),
        );
        let host = layout::with_overlays(
            el().w(vw).h(vh),
            vec![panel.pin(Some(left), Some(top), None, None).unmirrored()],
        )
        .on_layout_tx(|s: &mut TestState, bounds, tx| {
            if !s.floating.set_host_bounds(bounds) {
                tx.live_only();
            }
        });
        let root = col()
            .w(vw + s.offset[0])
            .h(vh + s.offset[1])
            .pl(s.offset[0])
            .pt(s.offset[1])
            .child(host);
        if s.rtl {
            root.dir(rune::Direction::Rtl)
        } else {
            root
        }
    }

    #[test]
    fn growing_floating_window_reclamps_within_viewport() {
        let mut s = TestState {
            floating: FloatingWindow::default(),
            panel_h: 100.0,
            clicks: 0,
            offset: [0.0, 0.0],
            rtl: false,
        };
        s.floating.position = Some([20.0, 288.0]);
        let mut rt = Runtime::new(s, test_view, (400.0, 400.0), Env::new(true, 1.0));
        rt.frame(0.016);
        rt.frame(0.016);
        let before = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("floating-panel"))
            .unwrap()
            .visible;
        assert!(
            (before[1] - 288.0).abs() <= 1.0,
            "expected y=288, got {before:?}"
        );

        // Grow panel from 100 -> 280 px without dragging.
        rt.update(|s, _| s.panel_h = 280.0);
        rt.frame(0.016);
        rt.frame(0.016);
        let after = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("floating-panel"))
            .unwrap()
            .visible;
        assert!(
            after[1] + after[3] <= 400.0 - 11.5,
            "grown panel must reclamp inside viewport, got {after:?}"
        );
    }

    #[test]
    fn dragging_inside_inset_overlay_parent_does_not_double_count_origin_and_keeps_buttons_clickable()
     {
        let s = TestState {
            floating: FloatingWindow::default(),
            panel_h: 100.0,
            clicks: 0,
            offset: [24.0, 40.0],
            rtl: false,
        };
        let mut rt = Runtime::new(s, test_view, (424.0, 440.0), Env::new(true, 1.0));
        rt.frame(0.016);
        rt.frame(0.016);
        let before = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("floating-panel"))
            .unwrap()
            .visible;
        assert!((before[0] - 44.0).abs() <= 1.0 && (before[1] - 60.0).abs() <= 1.0);

        let (hx, hy) = rt.find("drag-handle").expect("drag handle");
        rt.pointer_down(hx, hy);
        rt.pointer_move(hx + 30.0, hy + 25.0);
        rt.pointer_up(hx + 30.0, hy + 25.0);
        rt.frame(0.016);
        rt.frame(0.016);
        let after = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("floating-panel"))
            .unwrap()
            .visible;
        assert!(
            (after[0] - (before[0] + 30.0)).abs() <= 1.5
                && (after[1] - (before[1] + 25.0)).abs() <= 1.5,
            "drag must move by delta without double-counting parent origin: before={before:?} after={after:?}"
        );

        let (bx, by) = rt.find("inner-btn").expect("inner button after drag");
        rt.pointer_down(bx, by);
        rt.pointer_up(bx, by);
        rt.frame(0.016);
        assert_eq!(
            rt.state.clicks, 1,
            "button inside moved window must remain clickable"
        );
    }

    #[test]
    fn cancelled_drag_restores_previous_position() {
        let mut s = TestState {
            floating: FloatingWindow::default(),
            panel_h: 100.0,
            clicks: 0,
            offset: [0.0, 0.0],
            rtl: false,
        };
        s.floating.position = Some([40.0, 50.0]);
        let mut rt = Runtime::new(s, test_view, (400.0, 400.0), Env::new(true, 1.0));
        rt.frame(0.016);
        rt.frame(0.016);
        rt.update(|s, tx| {
            s.floating.drag(WindowDrag::Start, tx);
            s.floating.drag(WindowDrag::Move([60.0, 70.0]), tx);
            s.floating.drag(WindowDrag::End(None), tx);
        });
        rt.frame(0.016);
        assert_eq!(rt.state.floating.position, Some([40.0, 50.0]));
    }

    #[test]
    fn dragging_in_rtl_moves_physically_right_without_teleportation() {
        let s = TestState {
            floating: FloatingWindow::default(),
            panel_h: 100.0,
            clicks: 0,
            offset: [24.0, 40.0],
            rtl: true,
        };
        let mut rt = Runtime::new(s, test_view, (424.0, 440.0), Env::new(true, 1.0));
        rt.frame(0.016);
        rt.frame(0.016);
        let before = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("floating-panel"))
            .unwrap()
            .visible;

        let (hx, hy) = rt.find("drag-handle").expect("drag handle");
        rt.pointer_down(hx, hy);
        rt.frame(0.016);
        let on_down = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("floating-panel"))
            .unwrap()
            .visible;
        assert!(
            (on_down[0] - before[0]).abs() <= 0.5 && (on_down[1] - before[1]).abs() <= 0.5,
            "pointer_down in RTL must not teleport window: before={before:?} on_down={on_down:?}"
        );

        rt.pointer_move(hx + 30.0, hy + 20.0);
        rt.frame(0.016);
        rt.pointer_up(hx + 30.0, hy + 20.0);
        rt.frame(0.016);
        let after = rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("floating-panel"))
            .unwrap()
            .visible;
        assert!(
            (after[0] - (before[0] + 30.0)).abs() <= 1.5
                && (after[1] - (before[1] + 20.0)).abs() <= 1.5,
            "RTL drag right (+dx) must move physically right: before={before:?} after={after:?}"
        );
    }

    #[test]
    fn wider_panel_near_right_edge_converges_and_non_finite_drag_is_ignored() {
        struct WideState {
            floating: FloatingWindow,
            fallback_width: f32,
            renders: Rc<Cell<usize>>,
        }

        fn wide_view(s: &WideState, _cx: &mut Cx<WideState>) -> El {
            s.renders.set(s.renders.get() + 1);
            let [left, top] =
                s.floating
                    .pin_in([300.0, 20.0], [400.0, 400.0], s.fallback_width, 12.0);
            let panel = s
                .floating
                .track_frame::<WideState>(col().key("wide-panel").w(260.0).h(100.0));
            layout::with_overlays(
                el().w(400.0).h(400.0),
                vec![panel.pin(Some(left), Some(top), None, None).unmirrored()],
            )
        }

        // Panel wider than `fallback_width` near the right edge must settle without relayout loops.
        let renders = Rc::new(Cell::new(0));
        let mut floating = FloatingWindow::default();
        floating.position = Some([300.0, 20.0]);
        let mut rt = Runtime::new(
            WideState {
                floating,
                fallback_width: 200.0,
                renders: renders.clone(),
            },
            wide_view,
            (400.0, 400.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.016);
        let renders_after_first = renders.get();
        let active_second = rt.frame(0.016);
        let active_third = rt.frame(0.016);
        assert!(
            (rt.state.floating.frame.get()[2] - 260.0).abs() <= 0.5,
            "expected tracked panel width 260, got {:?}",
            rt.state.floating.frame.get()
        );
        assert_eq!(
            renders.get(),
            renders_after_first,
            "wider panel must not re-trigger layout after initial frame"
        );
        assert!(
            !active_second && !active_third,
            "wider panel must settle cleanly: second={active_second} third={active_third}"
        );

        // When `fallback_width` is 0, measured width still reclamps once and then settles.
        let zero_renders = Rc::new(Cell::new(0));
        let mut zero_floating = FloatingWindow::default();
        zero_floating.position = Some([300.0, 20.0]);
        let mut zero_rt = Runtime::new(
            WideState {
                floating: zero_floating,
                fallback_width: 0.0,
                renders: zero_renders.clone(),
            },
            wide_view,
            (400.0, 400.0),
            Env::new(true, 1.0),
        );
        zero_rt.frame(0.016);
        zero_rt.frame(0.016);
        let zero_after_reclamp = zero_renders.get();
        zero_rt.frame(0.016);
        let zero_settled = zero_rt.frame(0.016);
        assert_eq!(
            zero_renders.get(),
            zero_after_reclamp,
            "zero-fallback reclamp must converge without extra renders"
        );
        assert!(!zero_settled);
        let zero_rect = zero_rt
            .elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some("wide-panel"))
            .unwrap()
            .visible;
        assert!(
            (zero_rect[0] - 128.0).abs() <= 1.0,
            "zero-fallback panel must reclamp using measured width 260 to x=128, got {zero_rect:?}"
        );

        // Non-finite drag deltas must be ignored without corrupting position.
        rt.update(|s, tx| {
            s.floating.position = Some([40.0, 50.0]);
            s.floating.drag(WindowDrag::Start, tx);
            s.floating.drag(WindowDrag::Move([f32::NAN, 10.0]), tx);
            s.floating.drag(WindowDrag::Move([10.0, f32::INFINITY]), tx);
            s.floating
                .drag(WindowDrag::Move([f32::NEG_INFINITY, 0.0]), tx);
        });
        assert_eq!(rt.state.floating.position(), Some([40.0, 50.0]));
    }
}
