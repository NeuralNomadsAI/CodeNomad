//! Shared draggable floating-window state and clamping over the application window.
use rune::{El, Phase, Tx};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug)]
pub enum WindowDrag {
    Start,
    Move([f32; 2]),
    End(Option<[f32; 2]>),
}

#[derive(Clone, Copy, Debug)]
struct LastPin {
    desired: [f32; 2],
    pinned: [f32; 2],
    viewport: [f32; 2],
    fallback_width: f32,
    inset: f32,
}

#[derive(Clone, Default)]
pub struct FloatingWindow {
    position: Option<[f32; 2]>,
    host_origin: [f32; 2],
    viewport: [f32; 2],
    frame: Rc<Cell<[f32; 4]>>,
    last_pin: Rc<Cell<Option<LastPin>>>,
    drag: Option<([f32; 2], Option<[f32; 2]>)>,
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
        self.drag = None;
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

    pub fn track_frame<S: 'static>(&self, element: El) -> El {
        let frame = self.frame.clone();
        let last_pin = self.last_pin.clone();
        element.on_layout_tx(move |_: &mut S, rect, tx| {
            frame.set(rect);
            let needs_reclamp = last_pin.get().is_some_and(|pin| {
                let w = if rect[2] > 0.0 {
                    rect[2]
                } else {
                    pin.fallback_width
                };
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
                let [fx, fy, fw, _] = self.frame.get();
                let start = if fw > 0.0 {
                    let [ox, oy] = self.host_origin;
                    [fx - ox, fy - oy]
                } else {
                    self.last_pin
                        .get()
                        .map(|pin| pin.pinned)
                        .or(self.position)
                        .unwrap_or([0.0, 0.0])
                };
                self.drag = Some((start, self.position));
                tx.live_only();
            }
            WindowDrag::Move([dx, dy]) => {
                let Some(([x, y], _)) = self.drag else {
                    tx.live_only();
                    return;
                };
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
                let next = at
                    .filter(|[dx, dy]| *dx != 0.0 || *dy != 0.0)
                    .map(|[dx, dy]| {
                        let raw = [x + dx, y + dy];
                        if let Some(pin) = self.last_pin.get() {
                            let [_, _, fw, fh] = self.frame.get();
                            let w = if fw > 0.0 { fw } else { pin.fallback_width };
                            clamp_position(raw, [w, fh.max(0.0)], pin.viewport, pin.inset)
                        } else {
                            raw
                        }
                    })
                    .or(original);
                if self.position == next {
                    tx.live_only();
                } else {
                    self.position = next;
                    tx.instant();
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
        let w = if measured_w > 0.0 {
            measured_w
        } else {
            fallback_width
        };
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
}
