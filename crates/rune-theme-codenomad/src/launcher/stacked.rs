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
        toolbar_height: Option<f32>,
        recent_rows: usize,
        pressed_browse: Option<f32>,
        status_height: Option<f32>,
    }

    fn rows_body(prefix: &str, count: usize, row_h: f32) -> rune::El {
        let mut list = col().w_full();
        for i in 0..count {
            let key = if i == 0 {
                prefix.to_owned()
            } else {
                format!("{prefix}-{i}")
            };
            list = list.child(el().key(key).w_full().h(row_h));
        }
        list
    }

    fn fixture_view(state: &LayoutFixture, cx: &mut Cx<LayoutFixture>) -> rune::El {
        let width = launcher::viewport_width(cx, 0.0);
        let stacked = launcher::is_stacked(width);
        let metrics = measure_stacked(cx, stacked, true, state.pressed_browse);
        let browse = launcher::card_with_toolbar(
            BROWSE_CARD_KEY,
            "Browse",
            "Browse",
            None,
            None,
            state.toolbar_height.map(|h| el().w_full().h(h)),
            rows_body("browse", state.browse_rows, 36.0),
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
            None,
            el().w_full().h(120.0),
            launcher::columns(stacked, metrics, browse, recent),
            state
                .status_height
                .map(|h| el().key("status-banner").w_full().h(h)),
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
                toolbar_height: None,
                recent_rows: 20,
                pressed_browse: None,
                status_height: None,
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
        let first_before = rect_of(&rt, "browse")[1];
        rt.wheel(
            browse_tall[0] + browse_tall[2] * 0.5,
            browse_tall[1] + browse_tall[3] * 0.5,
            -200.0,
        );
        rt.frame(0.02);
        let first_after = rect_of(&rt, "browse")[1];
        assert!(
            first_after < first_before - 10.0,
            "tall stacked Browse must scroll internally: {first_before} -> {first_after}"
        );

        // A multi-line device approval prompt still leaves one full machine row.
        rt.update(|s, _| s.toolbar_height = Some(210.0));
        rt.frame(0.02);
        rt.frame(0.02);
        assert!(rect_of(&rt, "launcher-browse-card-scroll")[3] >= 36.0);
        let footer = rect_of(&rt, "launcher-browse-card-footer");
        assert!(footer[1] + footer[3] <= rect_of(&rt, RECENT_CARD_KEY)[1]);

        // Wide viewport keeps equal-height side-by-side panels.
        rt.update(|s, _| {
            s.browse_rows = 1;
            s.toolbar_height = None;
        });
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

    #[test]
    fn stacked_budget_shrinks_after_tall_viewport_and_when_status_appears() {
        let mut rt = Runtime::new(
            LayoutFixture {
                browse_rows: 1,
                toolbar_height: None,
                recent_rows: 20,
                pressed_browse: None,
                status_height: None,
            },
            fixture_view,
            (390.0, 850.0),
            Env::new(false, 1.0),
        );
        rt.frame(0.0);
        let recent_850 = rect_of(&rt, RECENT_CARD_KEY)[3];

        // Grow to a tall viewport, then shrink back down — Recent must shrink back without ratcheting.
        rt.set_viewport((390.0, 1319.0), 1.0);
        rt.frame(0.02);
        let recent_1319 = rect_of(&rt, RECENT_CARD_KEY)[3];
        assert!(
            recent_1319 > recent_850 + 300.0,
            "Recent should grow at 1319: 850={recent_850} 1319={recent_1319}"
        );

        rt.set_viewport((390.0, 850.0), 1.0);
        rt.frame(0.02);
        let recent_back_850 = rect_of(&rt, RECENT_CARD_KEY)[3];
        assert!(
            (recent_back_850 - recent_850).abs() <= 0.5,
            "Recent must shrink back to exact 850 height without ratcheting: initial={recent_850} after={recent_back_850}"
        );

        rt.set_viewport((390.0, 620.0), 1.0);
        rt.frame(0.02);
        let browse_620 = rect_of(&rt, BROWSE_CARD_KEY)[3];
        let recent_620 = rect_of(&rt, RECENT_CARD_KEY)[3];
        assert!(
            recent_620 < recent_850 - 50.0 && recent_620 <= 620.0 - browse_620 + 0.5,
            "Recent must shrink at 620 after 1319: browse={browse_620} recent={recent_620} recent_850={recent_850}"
        );

        // Showing a status banner at 850 shrinks stacked Recent cleanly so footer stays in viewport.
        rt.set_viewport((390.0, 850.0), 1.0);
        rt.frame(0.02);
        rt.update(|s, _| s.status_height = Some(48.0));
        rt.frame(0.02);
        let recent_with_status = rect_of(&rt, RECENT_CARD_KEY)[3];
        let footer_with_status = rect_of(&rt, "footer-pill");
        assert!(
            recent_with_status < recent_850 - 40.0,
            "status banner must reduce stacked Recent height: without={recent_850} with={recent_with_status}"
        );
        assert!(
            footer_with_status[1] + footer_with_status[3] <= 850.0 + 0.5,
            "footer must remain inside 850 viewport when status appears: {footer_with_status:?}"
        );

        // Clearing status restores full height.
        rt.update(|s, _| s.status_height = None);
        rt.frame(0.02);
        let recent_cleared = rect_of(&rt, RECENT_CARD_KEY)[3];
        assert!(
            (recent_cleared - recent_850).abs() <= 0.5,
            "clearing status must restore stacked Recent height: expected={recent_850} got={recent_cleared}"
        );
    }
}
