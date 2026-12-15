//! Shared anchored popover, tooltip, and hover-card surface chrome, placement, dismissal, and
//! focus-return helpers built on `rune_kit::popover` and `rune_kit::headless`.
//!
//! Remaining `rune-kit` (`50ee34cb1`) gaps bridged by this module (tracked upstream in
//! `anomalyco/rune#7907` and `#7919`):
//! - `rune_kit::Popover::non_blocking_dismiss(true)` closes on any press outside the surface,
//!   including the toggle trigger itself, so click-to-toggle triggers close on pointer-down and
//!   immediately re-open on pointer-up; [`non_blocking_surface`] checks `tx.element_at_in` against
//!   the anchor so trigger clicks toggle cleanly.
//! - `rune_kit::Popover` hardcodes `{key}-content`, `Kit::elevation.md`, and `Kit::popover_escape`
//!   without per-instance focusable/key hooks or a distinct focus-return target.
//! - `rune_kit::headless::{Popover, Tooltip, HoverCard}` and `rune_kit::{Tooltip, HoverCard}`
//!   have no split `build_overlay`/`anchor_key` mode for externally mounted anchors, and
//!   `TooltipStyle::from_kit(..., Compact)` hardcodes `radius: 4.0` and `layer_01` fill.

use crate::{kit, layout, tokens};
use rune::{El, Transition, Tx, col};
use rune_kit::{Placement, headless::Dismiss, popover};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PopoverBorder {
    None,
    /// Full 1 px `border-base` ring.
    Base,
    /// Half-alpha 1 px `border-base` ring matching `Kit::popover_metrics`.
    Subtle,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PopoverElevation {
    None,
    /// `Kit::elevation.md` (`panel-shadow`).
    Panel,
    /// `Kit::elevation.floating` (`popover-shadow`).
    Floating,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum PopoverTransition {
    /// `rune_kit::popover::anchored`'s default instant-in / fade-out transition.
    FadeOut,
    /// Unchanged visual mount/unmount with `Transition::identity()` (removal settles silently).
    Identity,
    /// Instant mount/unmount with `Transition::none()`.
    None,
}

/// Applies CodeNomad's square-cornered (`k.radius.md == 0`) `surface-overlay` fill and border.
pub(crate) fn overlay_chrome(
    surface: El,
    dark: bool,
    border: PopoverBorder,
    border_layout: bool,
) -> El {
    let t = tokens(dark);
    let k = kit(dark);
    let mut el = surface.radius(k.radius.md).fill(t.color("surface-overlay"));
    el = match border {
        PopoverBorder::None => el,
        PopoverBorder::Base => el.border(1.0, t.color("border-base")),
        PopoverBorder::Subtle => el.border(1.0, t.color("border-base").alpha(0.5)),
    };
    if border_layout && border != PopoverBorder::None {
        el = el.border_layout();
    }
    el
}

/// Non-blocking anchored popover root: clicks inside stay on the surface without stealing focus,
/// clicks on `anchor` leave toggling to the trigger, other outside clicks dismiss while passing
/// through, and unmounting while focused returns focus to `anchor`.
pub(crate) fn non_blocking_surface<S: 'static>(
    anchor: &str,
    dismiss: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let trigger = anchor.to_owned();
    let dismiss = Rc::new(dismiss);
    col()
        .preserve_focus_on_press(true)
        .focus_return(anchor)
        .on_background_press(|_: &mut S, tx: &mut Tx| tx.live_only())
        .on_secondary_press(|_: &mut S, _, tx| tx.live_only())
        .on_any_press(move |_: &mut S, _, point, tx| {
            if (0.0..point.w).contains(&point.x) && (0.0..point.h).contains(&point.y) {
                tx.live_only();
                return;
            }
            let dismiss = dismiss.clone();
            tx.element_at_in(
                &trigger,
                point.window_x,
                point.window_y,
                move |s: &mut S, hit, tx| {
                    if hit.is_none() {
                        dismiss(s, tx);
                    }
                },
            );
        })
}

/// Elevates and anchors `surface` to `anchor_key` using `rune_kit::popover::anchored`,
/// optionally constrained to `bounds`.
pub(crate) fn anchor_surface(
    surface: El,
    anchor_key: &str,
    placement: Placement,
    gap: f32,
    bounds: Option<&str>,
    elevation: PopoverElevation,
    transition: PopoverTransition,
) -> El {
    let k = kit(layout::dark());
    let surface = match elevation {
        PopoverElevation::None => surface,
        PopoverElevation::Panel => k.elevate(surface, &k.elevation.md),
        PopoverElevation::Floating => k.elevate(surface, &k.elevation.floating),
    };
    let mut anchored = popover::anchored(&k, surface, anchor_key, placement, gap);
    if let Some(bounds) = bounds {
        anchored = anchored.anchored_in(bounds);
    }
    match transition {
        PopoverTransition::FadeOut => anchored,
        PopoverTransition::Identity => anchored.transition(Transition::identity()),
        PopoverTransition::None => anchored.transition(Transition::none()),
    }
}

/// Mounts a blocking outside-press scrim associated with `anchor_key` via
/// `rune_kit::headless::Dismiss::outside_only_tx` and pushes the elevated, anchored surface with
/// `focus_return(anchor_key)` into `layer`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn mount_scrim_popover<S: 'static>(
    surface: El,
    scrim_key: &str,
    anchor_key: &str,
    placement: Placement,
    gap: f32,
    bounds: Option<&str>,
    elevation: PopoverElevation,
    transition: PopoverTransition,
    on_dismiss: impl Fn(&mut S, &mut Tx) + 'static,
    layer: &mut Vec<El>,
) {
    let surface = Dismiss::outside_only_tx(scrim_key, on_dismiss).mount_anchored(
        surface.focus_return(anchor_key),
        anchor_key,
        layer,
    );
    layer.push(anchor_surface(
        surface, anchor_key, placement, gap, bounds, elevation, transition,
    ));
}

#[cfg(test)]
#[path = "popover_tests.rs"]
mod tests;
