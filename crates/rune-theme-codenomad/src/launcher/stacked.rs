//! Stacked Home launcher panel sizing mirroring CSS Grid `grid-auto-rows: minmax(0, max-content)`
//! and `--folder-home-pressed-browse-height` from `styles/components/folder-home.css`.
use crate::{Space, layout::dark, tokens};
use rune::Cx;

use super::PANEL_MIN_HEIGHT;

pub const BROWSE_CARD_KEY: &str = "launcher-browse-card";
pub const RECENT_CARD_KEY: &str = "launcher-recent-card";
pub(crate) const VIEWPORT_KEY: &str = "launcher-home-scroll";
pub(crate) const ACTIONS_KEY: &str = "launcher-home-actions";
pub(crate) const HERO_KEY: &str = "launcher-home-hero";
pub(crate) const STATUS_KEY: &str = "launcher-home-status";
pub(crate) const FOOTER_KEY: &str = "launcher-home-footer";
pub(crate) const STACKED_COLUMNS_KEY: &str = "launcher-home-columns-stacked";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StackedMetrics {
    pub browse_height: Option<f32>,
    pub recent_height: Option<f32>,
    pub(super) browse_min: f32,
}

impl StackedMetrics {
    pub(super) fn stacked_min(&self) -> f32 {
        self.browse_min.max(PANEL_MIN_HEIGHT)
            + PANEL_MIN_HEIGHT
            + tokens(dark()).space(Space::Md).px()
    }
}

fn finite_non_negative(value: f32) -> Option<f32> {
    (value.is_finite() && value >= 0.0).then_some(value)
}

fn sanitize(value: f32) -> f32 {
    finite_non_negative(value).unwrap_or(0.0)
}

fn measured_height<S>(cx: &Cx<S>, key: &str) -> Option<f32> {
    cx.layout_size(key)
        .and_then(|size| finite_non_negative(size[1]))
}

fn measured_card<S>(cx: &Cx<S>, card_key: &str, has_footer: bool) -> Option<(f32, f32)> {
    // Read every key unconditionally so Rune registers all watches on the first pass.
    let header = measured_height(cx, &format!("{card_key}-header"));
    let toolbar = measured_height(cx, &format!("{card_key}-toolbar")).unwrap_or(0.0);
    let content = measured_height(cx, &format!("{card_key}-content"));
    let footer = if has_footer {
        measured_height(cx, &format!("{card_key}-footer"))
    } else {
        Some(0.0)
    };
    // Card::canvas() adds a 1px top and 1px bottom border via border_layout().
    let fixed = header? + toolbar + footer? + 2.0;
    Some((fixed, (fixed + content?).ceil()))
}

/// Allocates stacked Browse and Recent panel heights like CSS Grid
/// `grid-auto-rows: minmax(0, max-content)` with an optional pinned Browse height
/// (`--folder-home-pressed-browse-height`) during a pointer press on Submit.
pub fn solve_stacked_heights(
    available_main_height: f32,
    gap: f32,
    browse_natural: f32,
    recent_natural: f32,
    pressed_browse_height: Option<f32>,
) -> (f32, f32) {
    let avail = (sanitize(available_main_height) - sanitize(gap)).max(0.0);
    let browse_nat = sanitize(browse_natural);
    let recent_nat = sanitize(recent_natural);
    if let Some(locked) = pressed_browse_height.and_then(finite_non_negative) {
        let recent_h = recent_nat.min((avail - locked).max(0.0));
        return (locked, recent_h);
    }
    if browse_nat + recent_nat <= avail {
        return (browse_nat, recent_nat);
    }
    let half = avail * 0.5;
    if browse_nat <= half {
        (browse_nat, (avail - browse_nat).max(0.0))
    } else if recent_nat <= half {
        ((avail - recent_nat).max(0.0), recent_nat)
    } else {
        (half, half)
    }
}

pub fn measure_stacked<S>(
    cx: &Cx<S>,
    stacked: bool,
    browse_has_footer: bool,
    pressed_browse_height: Option<f32>,
) -> StackedMetrics {
    // Approval, TLS and validation controls can expand the toolbar. Keep at least one
    // machine reachable and let the outer Home viewport handle very short windows.
    let browse = measured_card(cx, BROWSE_CARD_KEY, browse_has_footer);
    let first_row = measured_height(cx, "browse-row").or(measured_height(cx, "browse"));
    let mut metrics = StackedMetrics {
        browse_min: browse.map_or(0.0, |(fixed, _)| {
            (fixed + first_row.unwrap_or_default()).ceil()
        }),
        ..Default::default()
    };
    if !stacked {
        return metrics;
    }
    let gap = tokens(dark()).space(Space::Md).px();
    let pad_y = gap;
    // Measure the outer viewport and non-main shell chrome unconditionally so the stacked
    // budget never depends on the previous frame's fixed panel heights (no shrink ratchet).
    let viewport_h = measured_height(cx, VIEWPORT_KEY);
    let actions_h = measured_height(cx, ACTIONS_KEY);
    let hero_h = measured_height(cx, HERO_KEY);
    let status_h = measured_height(cx, STATUS_KEY);
    let footer_h = measured_height(cx, FOOTER_KEY);
    let recent = measured_card(cx, RECENT_CARD_KEY, false);
    let (Some(viewport_h), Some(hero_h), Some((_, browse_nat)), Some((_, recent_nat))) =
        (viewport_h, hero_h, browse, recent)
    else {
        return metrics;
    };
    let mut chrome_h = pad_y * 2.0 + hero_h + gap;
    for optional_h in [actions_h, status_h, footer_h].into_iter().flatten() {
        chrome_h += optional_h + gap;
    }
    let main_budget = (viewport_h - chrome_h).max(metrics.stacked_min());
    let (browse_h, recent_h) = solve_stacked_heights(
        main_budget,
        gap,
        browse_nat,
        recent_nat,
        pressed_browse_height,
    );
    // The first touch can enlarge controls mid-press. Apply the new minimum on release.
    let browse_h = if pressed_browse_height.is_some() {
        browse_h
    } else {
        browse_h.max(metrics.browse_min)
    };
    metrics.browse_height = Some(browse_h);
    metrics.recent_height = Some(recent_h.min((main_budget - gap - browse_h).max(0.0)));
    metrics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solve_stacked_heights_matches_minmax_max_content_contract() {
        // Both short: each panel takes only its natural height.
        assert_eq!(
            solve_stacked_heights(600.0, 16.0, 140.0, 120.0, None),
            (140.0, 120.0)
        );
        // Short Browse + long Recent: Browse stays compact, Recent takes the rest.
        assert_eq!(
            solve_stacked_heights(600.0, 16.0, 140.0, 1100.0, None),
            (140.0, 444.0)
        );
        // Long Browse + short Recent: Recent stays compact, Browse takes the rest.
        assert_eq!(
            solve_stacked_heights(600.0, 16.0, 520.0, 120.0, None),
            (464.0, 120.0)
        );
        // Both tall: both share available height equally.
        assert_eq!(
            solve_stacked_heights(600.0, 16.0, 520.0, 1100.0, None),
            (292.0, 292.0)
        );
        // Pressed Browse lock holds Browse steady when Recents arrive mid-press.
        assert_eq!(
            solve_stacked_heights(600.0, 16.0, 520.0, 1100.0, Some(464.0)),
            (464.0, 120.0)
        );
        // Pressed Browse lock holds Browse steady when SideCars arrive mid-press.
        assert_eq!(
            solve_stacked_heights(600.0, 16.0, 520.0, 1100.0, Some(140.0)),
            (140.0, 444.0)
        );
    }
}
