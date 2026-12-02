//! Stacked Home launcher panel sizing mirroring CSS Grid `grid-auto-rows: minmax(0, max-content)`
//! and `--folder-home-pressed-browse-height` from `styles/components/folder-home.css`.
use crate::{Space, layout::dark, tokens};
use rune::Cx;

use super::PANEL_MIN_HEIGHT;

pub const BROWSE_CARD_KEY: &str = "launcher-browse-card";
pub const RECENT_CARD_KEY: &str = "launcher-recent-card";
pub(crate) const STACKED_COLUMNS_KEY: &str = "launcher-home-columns-stacked";
/// Mirrors `min-height: 33rem` (two 16rem panels plus 1rem gap) in `folder-home.css`.
pub(crate) const STACKED_MAIN_MIN_HEIGHT: f32 = PANEL_MIN_HEIGHT * 2.0 + 16.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StackedMetrics {
    pub browse_height: Option<f32>,
    pub recent_height: Option<f32>,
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

fn measured_card_natural<S>(cx: &Cx<S>, card_key: &str, has_footer: bool) -> Option<f32> {
    // Read every key unconditionally so Rune registers all watches on the first pass.
    let header = measured_height(cx, &format!("{card_key}-header"));
    let content = measured_height(cx, &format!("{card_key}-content"));
    let footer = if has_footer {
        measured_height(cx, &format!("{card_key}-footer"))
    } else {
        Some(0.0)
    };
    Some((header? + content? + footer?).ceil())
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
    if !stacked {
        return StackedMetrics::default();
    }
    let gap = tokens(dark()).space(Space::Md).px();
    let main_h = measured_height(cx, STACKED_COLUMNS_KEY);
    let browse_nat = measured_card_natural(cx, BROWSE_CARD_KEY, browse_has_footer);
    let recent_nat = measured_card_natural(cx, RECENT_CARD_KEY, false);
    let (Some(main_h), Some(browse_nat), Some(recent_nat)) = (main_h, browse_nat, recent_nat)
    else {
        return StackedMetrics::default();
    };
    let (browse_h, recent_h) = solve_stacked_heights(
        main_h.max(STACKED_MAIN_MIN_HEIGHT),
        gap,
        browse_nat,
        recent_nat,
        pressed_browse_height,
    );
    StackedMetrics {
        browse_height: Some(browse_h),
        recent_height: Some(recent_h),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher;
    use rune::{Env, Runtime, col, el};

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

    struct LayoutFixture {
        browse_rows: usize,
        recent_rows: usize,
        pressed_browse: Option<f32>,
    }

    fn rows_body(prefix: &str, count: usize, row_h: f32) -> rune::El {
        let mut list = col().w_full();
        for i in 0..count {
            list = list.child(el().key(format!("{prefix}-{i}")).w_full().h(row_h));
        }
        list
    }

    fn fixture_view(state: &LayoutFixture, cx: &mut Cx<LayoutFixture>) -> rune::El {
        let width = launcher::viewport_width(cx, 0.0);
        let stacked = launcher::is_stacked(width);
        let metrics = measure_stacked(cx, stacked, true, state.pressed_browse);
        let browse = launcher::card(
            BROWSE_CARD_KEY,
            "Browse",
            "Browse",
            None,
            None,
            rows_body("browse-item", state.browse_rows, 36.0),
            Some(el().w_full().h(36.0)),
            true,
        );
        let recent = launcher::card(
            RECENT_CARD_KEY,
            "Recent tabs",
            "Recent tabs",
            None,
            None,
            rows_body("recent-item", state.recent_rows, 48.0),
            None,
            true,
        );
        launcher::shell(
            stacked,
            false,
            None,
            el().w_full().h(120.0),
            launcher::columns(stacked, metrics, browse, recent),
            None,
            Some(el().key("footer-pill").w_full().h(20.0)),
        )
    }

    fn rect_of(rt: &Runtime<LayoutFixture>, key: &str) -> [f32; 4] {
        rt.elements()
            .into_iter()
            .find(|n| n.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("missing {key}"))
            .rect
    }

    #[test]
    fn stacked_panels_size_independently_bound_tall_browse_and_preserve_wide_equal_heights() {
        let mut rt = Runtime::new(
            LayoutFixture {
                browse_rows: 1,
                recent_rows: 20,
                pressed_browse: None,
            },
            fixture_view,
            (390.0, 850.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let browse_850 = rect_of(&rt, BROWSE_CARD_KEY);
        let recent_850 = rect_of(&rt, RECENT_CARD_KEY);
        assert!(
            browse_850[3] < PANEL_MIN_HEIGHT,
            "short Browse should stay compact: {browse_850:?}"
        );
        assert!(
            recent_850[3] >= PANEL_MIN_HEIGHT && recent_850[3] > browse_850[3],
            "long Recent should take remaining height: browse={browse_850:?} recent={recent_850:?}"
        );

        // Tall Browse with long Recents stays bounded and scrollable inside the viewport.
        rt.update(|s, _| s.browse_rows = 12);
        rt.frame(0.02);
        let browse_tall = rect_of(&rt, BROWSE_CARD_KEY);
        let recent_tall = rect_of(&rt, RECENT_CARD_KEY);
        assert!(
            (browse_tall[3] - recent_tall[3]).abs() <= 1.0,
            "two tall stacked panels share available height equally: browse={browse_tall:?} recent={recent_tall:?}"
        );
        assert!(
            browse_tall[3] < 450.0,
            "tall Browse must stay viewport-bounded instead of expanding unboundedly: {browse_tall:?}"
        );
        let first_before = rect_of(&rt, "browse-item-0")[1];
        rt.wheel(
            browse_tall[0] + browse_tall[2] * 0.5,
            browse_tall[1] + browse_tall[3] * 0.5,
            -200.0,
        );
        rt.frame(0.02);
        let first_after = rect_of(&rt, "browse-item-0")[1];
        assert!(
            first_after < first_before - 10.0,
            "tall stacked Browse must scroll internally: {first_before} -> {first_after}"
        );

        // Wide viewport keeps equal-height side-by-side panels.
        rt.update(|s, _| s.browse_rows = 1);
        rt.set_viewport((1280.0, 850.0), 1.0);
        rt.frame(0.02);
        let wide_browse = rect_of(&rt, BROWSE_CARD_KEY);
        let wide_recent = rect_of(&rt, RECENT_CARD_KEY);
        assert!(
            (wide_browse[3] - wide_recent[3]).abs() <= 0.5 && wide_browse[3] >= PANEL_MIN_HEIGHT,
            "wide panels must match heights: browse={wide_browse:?} recent={wide_recent:?}"
        );
        assert!(
            (wide_browse[1] - wide_recent[1]).abs() <= 0.5
                && wide_browse[0] + wide_browse[2] < wide_recent[0],
            "wide panels must sit side-by-side: browse={wide_browse:?} recent={wide_recent:?}"
        );
    }
}
