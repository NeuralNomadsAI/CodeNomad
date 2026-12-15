//! Unified splitter and resize-handle primitive backed by `rune_kit::headless::split_drag`.
//!
//! Shared by side-panel splitters (`shell::panel_grip`) and the composer top resize handle
//! (`composer::resize_handle`) so every separator in CodeNomad exposes consistent WAI-ARIA
//! semantics (`role="separator"`, `orientation`, `range_value`, `range_step`), keyboard stepping
//! (`Arrow`, `Shift+Arrow`, `Home`, `End`, `Enter`/`Space` reset), double-click reset, assistive
//! range actions (`on_step`, `on_set_value`), and clamped 1-D pointer drags with cancel rollback.
//!
//! Verified `rune-kit` (`51bc5b5`) gaps preventing full drop-in adoption of `SplitView` / `SplitPane`:
//! - `SplitView` (`crates/rune-kit-core/src/shell/split.rs:511-521, 541-547, 594-600`) owns and
//!   renders a 48 pt titlebar band (`sidebar-titlebar`, `toolbar`, `window_drag()`) and fills the
//!   root with `c.bg_deep`, whereas CodeNomad mounts its own cross-platform `WindowTitlebar` and
//!   project tab strip above the session shell.
//! - `SplitView` (`crates/rune-kit-core/src/shell/split/slot.rs:395-398, 427-436`) hardcodes
//!   `"sidebar-pane"` / `"inspector-pane"` and `"sidebar-grip"` / `"inspector-grip"` keys and
//!   English `"Sidebar"` / `"Inspector"` region labels, omits `.orientation(Orientation::Vertical)`,
//!   leaves grips visually transparent on hover/hold, and omits `.touch_drags_at_once()`.
//! - `SplitView` (`crates/rune-kit-core/src/shell/split.rs:420-473`) only mounts a leading toggle
//!   button (no trailing toggle), and `PaneState::drag_to` (`shell/pane.rs:284-291`) auto-collapses
//!   below `min * 0.5` instead of clamping to `[PANEL_MIN, max]`.
//! - `SplitView` narrow handling (`shell/split/narrow.rs:111-122, 145-194`, `slot.rs:358-387`)
//!   drops panes without compressing a docked panel down toward `PANEL_MIN` first, only peeks the
//!   leading sidebar (never floating the right panel full-width with inert background columns),
//!   lacks per-orientation touch memory, and has no width-change callback for external persistence.
//! - `SplitPane` (`crates/rune-kit-core/src/shell/split_pane.rs:175-179, 203, 248-257`,
//!   `split_pane/build.rs:93-157`) is a two-pane `0.0..=1.0` ratio flex split rather than a
//!   3-column persisted point-width shell or an intrinsic-height composer with an overlaid zero-flow
//!   top handle; its overlay mode floats only `second` with hardcoded `bg_base`/`elevation.floating`,
//!   and its handle supports neither a disabled state nor a hover accent bar.

use rune::{Cursor, Drag, El, Key, KeyEvent, Mods, Orientation, Phase, Tx};
use rune_kit::headless::split_drag::{
    self, DragDirection, SplitDragConfig, SplitDragEffect, SplitDragEvent, SplitDragState,
    SplitKeyAxis, SplitKeyConfig, SplitKeyOutcome, clamp_value, step_key,
};
use std::rc::Rc;

/// Coarse-step multiplier for `Shift+Arrow` relative to the plain arrow fine step,
/// matching `rune_kit::SplitView`'s `(8.0, 32.0)` ratio.
pub(crate) const COARSE_STEP_MULTIPLIER: f32 = 4.0;

/// Unified lifecycle delivered by CodeNomad's side-panel and composer resize handles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Resize {
    /// Pointer press began a drag gesture (`clicks` from `Drag::clicks`).
    Start { clicks: u32 },
    /// Pointer moved along the resize axis (`travel` is signed so positive grows; `value` is
    /// pre-clamped to the handle's `[min, max]` range from the drag start value).
    Move { travel: f32, value: f32 },
    /// Pointer drag ended (`cancelled == true` on Escape, focus loss, or pointer preemption).
    End { cancelled: bool },
    /// Keyboard arrow, `End`, or assistive range action produced a clamped target dimension.
    Set(f32),
    /// Keyboard `Home`, `Enter`/`Space`, or double-click requested resetting to the default size.
    Reset,
}

/// Terminal outcome emitted by [`SplitterDrag::end`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SplitDragOutcome {
    Committed { value: f32, changed: bool },
    Cancelled { restore: f32, changed: bool },
}

/// Reusable 1-D clamped drag state machine backed by `rune_kit::headless::split_drag::SplitDragState`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SplitterDrag {
    state: SplitDragState,
}

impl SplitterDrag {
    const CONFIG: SplitDragConfig = SplitDragConfig::points().ignore_multi_click(true);

    /// Whether a primary pointer press or drag is currently active.
    pub const fn is_active(&self) -> bool {
        self.state.is_active()
    }

    /// Starts a drag from `value` clamped within `[min, max]`. Multi-clicks (`clicks > 1`) are
    /// ignored so double-click reset does not flash a held drag state.
    pub fn start(&mut self, value: f32, min: f32, max: f32, clicks: u32) -> bool {
        self.state = SplitDragState::Idle;
        let _ = split_drag::step(
            &mut self.state,
            SplitDragEvent::press_clicks(0.0, value, min, max, clicks),
            &Self::CONFIG,
        );
        self.state.is_active()
    }

    /// Advances an active drag by signed axis travel (`+` grows, `-` shrinks) and returns the new
    /// clamped value when it changed or hit an exact bound.
    pub fn move_by(&mut self, signed_travel: f32) -> Option<f32> {
        split_drag::step(
            &mut self.state,
            SplitDragEvent::Moved {
                position: signed_travel,
            },
            &Self::CONFIG,
        )
        .live()
    }

    /// Finishes an active drag, returning commit or cancel rollback details.
    pub fn end(&mut self, cancelled: bool) -> Option<SplitDragOutcome> {
        let event = if cancelled {
            SplitDragEvent::Cancel
        } else {
            SplitDragEvent::Release
        };
        match split_drag::step(&mut self.state, event, &Self::CONFIG).effect {
            Some(SplitDragEffect::Commit { value, changed }) => {
                Some(SplitDragOutcome::Committed { value, changed })
            }
            Some(SplitDragEffect::Cancel { restore, changed }) => {
                Some(SplitDragOutcome::Cancelled { restore, changed })
            }
            _ => None,
        }
    }

    /// Drops any active drag immediately without emitting a commit or cancel outcome.
    pub fn cancel(&mut self) {
        self.state = SplitDragState::Idle;
    }
}

/// Drag and ARIA axis of a resize handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SplitterAxis {
    /// Horizontal drag (`Left`/`Right`, `dx`) across a vertical separator bar.
    Horizontal,
    /// Vertical drag (`Up`/`Down`, `dy`) across a horizontal separator bar.
    Vertical,
}

impl SplitterAxis {
    const fn aria_orientation(self) -> Orientation {
        match self {
            Self::Horizontal => Orientation::Vertical,
            Self::Vertical => Orientation::Horizontal,
        }
    }

    const fn key_axis(self) -> SplitKeyAxis {
        match self {
            Self::Horizontal => SplitKeyAxis::Horizontal,
            Self::Vertical => SplitKeyAxis::Vertical,
        }
    }

    const fn cursor(self) -> Cursor {
        match self {
            Self::Horizontal => Cursor::ResizeColumn,
            Self::Vertical => Cursor::ResizeNs,
        }
    }

    const fn drag_travel(self, drag: &Drag) -> f32 {
        match self {
            Self::Horizontal => drag.dx,
            Self::Vertical => drag.dy,
        }
    }
}

/// Resolves horizontal drag/arrow direction for a side-panel splitter so positive movement widens
/// the leading panel in LTR (and trailing panel in RTL) and mirrors cleanly when flipped.
pub(crate) const fn panel_direction(leading: bool, rtl: bool) -> DragDirection {
    DragDirection::from_reversed(!leading ^ rtl)
}

/// Semantic, range, and interaction configuration for [`attach_splitter`].
pub(crate) struct SplitterSpec<'a> {
    pub(crate) key: &'a str,
    pub(crate) label: &'a str,
    pub(crate) help: Option<&'a str>,
    pub(crate) axis: SplitterAxis,
    pub(crate) direction: DragDirection,
    pub(crate) value: f32,
    pub(crate) min: f32,
    pub(crate) max: f32,
    pub(crate) fine_step: f32,
    pub(crate) coarse_step: f32,
    pub(crate) disabled: bool,
    pub(crate) touch_drags_at_once: bool,
}

fn normalized_range(value: f32, min: f32, max: f32) -> (f32, f32, f32) {
    let lo = if min.is_finite() { min } else { 0.0 };
    let hi = if max.is_finite() { max.max(lo) } else { lo };
    let val = clamp_value(value, lo, hi).unwrap_or(lo);
    (val, lo, hi)
}

/// Attaches shared separator ARIA metadata, resize cursor, pointer drag, double-click reset,
/// keyboard stepping (`step_key` + `Home`/`Enter`/`Space` reset), and assistive range handlers
/// (`on_step`, `on_set_value`) onto a themed splitter surface.
pub(crate) fn attach_splitter<S: 'static>(
    base: El,
    spec: SplitterSpec<'_>,
    on_resize: impl Fn(&mut S, Resize, &mut Tx) + 'static,
) -> El {
    let (val, lo, hi) = normalized_range(spec.value, spec.min, spec.max);
    let fine = if spec.fine_step.is_finite() && spec.fine_step > 0.0 {
        spec.fine_step
    } else {
        8.0
    };
    let coarse = if spec.coarse_step.is_finite() && spec.coarse_step > 0.0 {
        spec.coarse_step
    } else {
        fine * COARSE_STEP_MULTIPLIER
    };

    let mut handle = base
        .key(spec.key)
        .role("separator")
        .orientation(spec.axis.aria_orientation())
        .label(spec.label)
        .range_value(f64::from(val), f64::from(lo), f64::from(hi))
        .range_step(f64::from(fine));
    if let Some(help) = spec.help {
        handle = handle.help(help);
    }
    if spec.disabled {
        return handle.disabled(true).aria_disabled(true).focusable(false);
    }

    let axis = spec.axis;
    let direction = spec.direction;
    let on_resize = Rc::new(on_resize);
    let on_drag = Rc::clone(&on_resize);
    let on_dbl = Rc::clone(&on_resize);
    let on_step = Rc::clone(&on_resize);
    let on_set = Rc::clone(&on_resize);
    let on_key = on_resize;

    handle = handle.focusable(true).cursor(axis.cursor());
    if spec.touch_drags_at_once {
        handle = handle.touch_drags_at_once();
    }
    handle
        .on_drag(move |s: &mut S, drag: &mut Drag, tx: &mut Tx| {
            let event = match drag.phase {
                Phase::Down => {
                    drag.data = val;
                    Resize::Start {
                        clicks: drag.clicks,
                    }
                }
                Phase::Move => {
                    let travel = direction.apply(axis.drag_travel(drag));
                    let value = clamp_value(drag.data + travel, lo, hi).unwrap_or(drag.data);
                    Resize::Move { travel, value }
                }
                Phase::Up => Resize::End {
                    cancelled: drag.cancelled(),
                },
            };
            on_drag(s, event, tx);
        })
        .on_double_press(move |s: &mut S, tx: &mut Tx| {
            on_dbl(s, Resize::Reset, tx);
        })
        .on_step(move |s: &mut S, steps: i32, tx: &mut Tx| {
            let next = clamp_value(val + steps as f32 * fine, lo, hi).unwrap_or(val);
            if (next - val).abs() > f32::EPSILON {
                on_step(s, Resize::Set(next), tx);
            } else {
                tx.live_only();
            }
        })
        .on_set_value(move |s: &mut S, value: f64, tx: &mut Tx| {
            if let Some(next) = clamp_value(value as f32, lo, hi)
                && (next - val).abs() > f32::EPSILON
            {
                on_set(s, Resize::Set(next), tx);
            } else {
                tx.live_only();
            }
        })
        .on_key(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
            let cfg = SplitKeyConfig::new(axis.key_axis(), direction, fine, coarse, lo, hi).end(hi);
            match step_key(val, ev, &cfg) {
                SplitKeyOutcome::Set { value, changed } => {
                    if changed {
                        on_key(s, Resize::Set(value), tx);
                    } else {
                        tx.live_only();
                    }
                    true
                }
                SplitKeyOutcome::Unhandled => {
                    if ev.mods != Mods::default() {
                        return false;
                    }
                    match &ev.key {
                        Key::Home => {
                            on_key(s, Resize::Reset, tx);
                            true
                        }
                        Key::Enter => {
                            if !tx.key_repeat() {
                                on_key(s, Resize::Reset, tx);
                            } else {
                                tx.live_only();
                            }
                            true
                        }
                        Key::Text(t) if t == " " => {
                            if !tx.key_repeat() {
                                on_key(s, Resize::Reset, tx);
                            } else {
                                tx.live_only();
                            }
                            true
                        }
                        _ => false,
                    }
                }
            }
        })
}

#[cfg(test)]
#[path = "splitter_tests.rs"]
mod tests;
