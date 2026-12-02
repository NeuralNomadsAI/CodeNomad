//! Shared draggable floating-window state and clamping over the application window.
use rune::{El, Phase, Tx};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug)]
pub enum WindowDrag {
    Start,
    Move([f32; 2]),
    End(Option<[f32; 2]>),
}

#[derive(Clone, Default)]
pub struct FloatingWindow {
    position: Option<[f32; 2]>,
    frame: Rc<Cell<[f32; 4]>>,
    drag: Option<([f32; 2], Option<[f32; 2]>)>,
}

impl FloatingWindow {
    pub fn reset(&mut self) {
        self.position = None;
        self.drag = None;
    }

    pub fn track_frame<S: 'static>(&self, element: El) -> El {
        let frame = self.frame.clone();
        element.on_layout_tx(move |_: &mut S, rect, tx| {
            frame.set(rect);
            tx.live_only();
        })
    }

    pub fn drag(&mut self, gesture: WindowDrag, tx: &mut Tx) {
        match gesture {
            WindowDrag::Start => {
                let [x, y, _, _] = self.frame.get();
                self.drag = Some(([x, y], self.position));
            }
            WindowDrag::Move([dx, dy]) => {
                if let Some(([x, y], _)) = self.drag {
                    self.position = Some([x + dx, y + dy]);
                    tx.instant();
                }
            }
            WindowDrag::End(at) => {
                if let Some(([x, y], original)) = self.drag.take() {
                    self.position = at.map(|[dx, dy]| [x + dx, y + dy]).or(original);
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
        let [vw, vh] = viewport;
        let [_, _, measured_w, measured_h] = self.frame.get();
        let w = if measured_w > 0.0 {
            measured_w
        } else {
            fallback_width
        };
        let h = measured_h.max(0.0);
        let [x, y] = self.position.unwrap_or(default_pos);
        if vw <= inset * 2.0 || vh <= inset * 2.0 {
            return [x.max(inset), y.max(inset)];
        }
        let max_x = (vw - w - inset).max(inset);
        let max_y = (vh - h - inset).max(inset);
        [x.clamp(inset, max_x), y.clamp(inset, max_y)]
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
