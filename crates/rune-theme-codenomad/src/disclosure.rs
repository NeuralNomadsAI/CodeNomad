//! Shared animated disclosure and selector chevrons matching Solid `.disclosure-chevron`
//! and `.selector-trigger-icon` (`transition: transform 150ms ease`, reduced-motion snap).

use crate::{MotionRole, layout, tokens};
use rune::{El, Icon, Spring, icon};
use std::f32::consts::{FRAC_PI_2, PI};

/// Critically-damped spring driven by `.disclosure-chevron`'s generated CSS duration token.
pub fn spring() -> Spring {
    Spring::new(
        tokens(layout::dark()).duration_seconds(MotionRole::Disclosure),
        0.0,
    )
}

/// Animated 90° disclosure chevron (`>` → `v`), mirrored in RTL.
pub fn chevron(open: bool, size: f32) -> El {
    glyph(
        &crate::workspace_tree::icons::CHEVRON_RIGHT,
        open,
        size,
        true,
    )
}

/// Animated 90° disclosure turn for a right-pointing glyph, optionally mirrored in RTL.
pub fn glyph(icon_glyph: &'static Icon, open: bool, size: f32, mirror_rtl: bool) -> El {
    let mut arrow = icon(icon_glyph, size)
        .key("disclosure-chevron")
        .icon_rotation(if open { FRAC_PI_2 } else { 0.0 })
        .motion(spring())
        .a11y_hidden();
    if mirror_rtl {
        arrow = arrow.mirror_in_rtl();
    }
    arrow
}

/// Animated 180° selector chevron (`v` → `^`) for combobox/select triggers and dock toggles.
pub fn selector_chevron(open: bool, size: f32) -> El {
    icon(&crate::workspace_tree::icons::CHEVRON_DOWN, size)
        .key("selector-chevron")
        .icon_rotation(if open { PI } else { 0.0 })
        .motion(spring())
        .a11y_hidden()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Color, Cx, Direction, Env, Runtime, col, render::KIND_GLYPH};

    struct Toggle {
        open: bool,
        mirror_rtl: bool,
        rtl: bool,
        instant_parent: bool,
        selector: bool,
    }

    fn render(s: &Toggle, cx: &mut Cx<Toggle>) -> El {
        layout::render_with_dark(cx, true, |_| {
            let arrow = if s.selector {
                selector_chevron(s.open, 12.0).color(Color::WHITE)
            } else {
                glyph(
                    &crate::workspace_tree::icons::CHEVRON_RIGHT,
                    s.open,
                    14.0,
                    s.mirror_rtl,
                )
                .color(Color::WHITE)
            };
            let mut root = col().size(64.0, 64.0).child(arrow);
            if s.rtl {
                root = root.dir(Direction::Rtl);
            }
            if s.instant_parent {
                root = root.instant_changes();
            }
            root
        })
    }

    fn glyph_turn(rt: &Runtime<Toggle>) -> f32 {
        rt.instances
            .iter()
            .find(|q| q.params[1] == KIND_GLYPH)
            .expect("chevron draws")
            .params[0]
    }

    #[test]
    fn disclosure_chevron_springs_smoothly_and_snaps_under_reduced_motion() {
        for reduced in [false, true] {
            let mut rt = Runtime::new(
                Toggle {
                    open: false,
                    mirror_rtl: true,
                    rtl: false,
                    instant_parent: false,
                    selector: false,
                },
                render,
                (64.0, 64.0),
                Env::new(true, 1.0),
            );
            rt.set_system_reduced_motion(reduced);
            rt.frame(0.0);
            assert!(
                glyph_turn(&rt).abs() < 1e-4,
                "closed chevron mounts upright at 0 rad"
            );

            rt.update(|s, _| s.open = true);
            rt.frame(1.0 / 60.0);
            rt.frame(1.0 / 60.0);
            let mid = glyph_turn(&rt);
            if reduced {
                assert!(
                    (mid - FRAC_PI_2).abs() < 1e-4,
                    "reduced motion snaps open immediately: {mid}"
                );
            } else {
                assert!(
                    mid > 0.05 && mid < FRAC_PI_2 - 0.05,
                    "opening chevron springs smoothly through intermediate angles: {mid}"
                );
            }

            for _ in 0..18 {
                rt.frame(1.0 / 60.0);
                assert!(
                    glyph_turn(&rt) <= FRAC_PI_2 + 1e-3,
                    "critically damped disclosure chevron must not overshoot"
                );
            }
            assert!(
                (glyph_turn(&rt) - FRAC_PI_2).abs() < 5e-3,
                "chevron settles open within ~330ms: {}",
                glyph_turn(&rt)
            );

            // Closing springs smoothly back to 0 without overshoot.
            rt.update(|s, _| s.open = false);
            rt.frame(1.0 / 60.0);
            rt.frame(1.0 / 60.0);
            let closing = glyph_turn(&rt);
            if reduced {
                assert!(
                    closing.abs() < 1e-4,
                    "reduced motion snaps closed: {closing}"
                );
            } else {
                assert!(
                    closing > 0.05 && closing < FRAC_PI_2 - 0.05,
                    "closing chevron springs smoothly back toward 0: {closing}"
                );
                for _ in 0..18 {
                    rt.frame(1.0 / 60.0);
                    assert!(
                        glyph_turn(&rt) >= -1e-3,
                        "critically damped closing chevron must not overshoot below 0"
                    );
                }
                assert!(
                    glyph_turn(&rt).abs() < 5e-3,
                    "closing chevron settles back to 0: {}",
                    glyph_turn(&rt)
                );
            }
        }
    }

    #[test]
    fn disclosure_chevron_respects_rtl_mirror_and_instant_changes_container() {
        let mut rtl_mirrored = Runtime::new(
            Toggle {
                open: true,
                mirror_rtl: true,
                rtl: true,
                instant_parent: false,
                selector: false,
            },
            render,
            (64.0, 64.0),
            Env::new(true, 1.0),
        );
        rtl_mirrored.frame(0.0);
        assert!(
            (glyph_turn(&rtl_mirrored) + FRAC_PI_2).abs() < 1e-4,
            "mirrored RTL open chevron negates its turn to point down: {}",
            glyph_turn(&rtl_mirrored)
        );

        let mut rtl_fixed = Runtime::new(
            Toggle {
                open: true,
                mirror_rtl: false,
                rtl: true,
                instant_parent: false,
                selector: false,
            },
            render,
            (64.0, 64.0),
            Env::new(true, 1.0),
        );
        rtl_fixed.frame(0.0);
        assert!(
            (glyph_turn(&rtl_fixed) - FRAC_PI_2).abs() < 1e-4,
            "non-mirrored RTL open chevron preserves +90 deg turn: {}",
            glyph_turn(&rtl_fixed)
        );

        // Inside an `.instant_changes()` container, sibling layout snaps while the chevron still turns.
        let mut instant_box = Runtime::new(
            Toggle {
                open: false,
                mirror_rtl: true,
                rtl: false,
                instant_parent: true,
                selector: false,
            },
            render,
            (64.0, 64.0),
            Env::new(true, 1.0),
        );
        instant_box.frame(0.0);
        instant_box.update(|s, _| s.open = true);
        instant_box.frame(1.0 / 60.0);
        instant_box.frame(1.0 / 60.0);
        let mid = glyph_turn(&instant_box);
        assert!(
            mid > 0.05 && mid < FRAC_PI_2 - 0.05,
            "chevron still springs inside instant_changes container: {mid}"
        );
    }

    #[test]
    fn selector_chevron_rotates_180_degrees_and_snaps_under_reduced_motion() {
        for reduced in [false, true] {
            let mut rt = Runtime::new(
                Toggle {
                    open: false,
                    mirror_rtl: false,
                    rtl: false,
                    instant_parent: false,
                    selector: true,
                },
                render,
                (64.0, 64.0),
                Env::new(true, 1.0),
            );
            rt.set_system_reduced_motion(reduced);
            rt.frame(0.0);
            assert!(glyph_turn(&rt).abs() < 1e-4);

            rt.update(|s, _| s.open = true);
            rt.frame(1.0 / 60.0);
            rt.frame(1.0 / 60.0);
            let mid = glyph_turn(&rt);
            if reduced {
                assert!((mid - PI).abs() < 1e-4);
            } else {
                assert!(
                    mid > 0.1 && mid < PI - 0.1,
                    "selector chevron springs toward 180 deg: {mid}"
                );
            }
        }
    }
}
