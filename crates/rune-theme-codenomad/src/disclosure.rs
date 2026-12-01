//! Shared animated disclosure and selector chevrons matching Solid `.disclosure-chevron`
//! and `.selector-trigger-icon` (`transition: transform 150ms ease`, reduced-motion snap).

use crate::{kit, layout};
use rune::{El, Icon, Spring, icon};
use std::f32::consts::{FRAC_PI_2, PI};

/// Critically-damped spring driven by `.disclosure-chevron`'s generated CSS duration token.
pub(crate) fn spring() -> Spring {
    kit(layout::dark()).motion.disclosure
}

/// Animated 90° disclosure chevron (`>` → `v`), keeping Solid's default non-mirrored RTL turn.
pub(crate) fn chevron(open: bool, size: f32) -> El {
    glyph(
        &crate::workspace_tree::icons::CHEVRON_RIGHT,
        open,
        size,
        false,
    )
}

/// Animated 90° disclosure chevron (`>` → `v`) mirrored in RTL (closed points left, open points down).
pub(crate) fn chevron_rtl(open: bool, size: f32) -> El {
    glyph(
        &crate::workspace_tree::icons::CHEVRON_RIGHT,
        open,
        size,
        true,
    )
}

/// Animated 90° disclosure turn for a right-pointing glyph, optionally mirrored in RTL.
pub(crate) fn glyph(icon_glyph: &'static Icon, open: bool, size: f32, mirror_rtl: bool) -> El {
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

/// Animated 90° disclosure turn for a down-pointing glyph (`-90°` closed → `0°` open), preserving
/// the exact unrotated open glyph. Mirrored in RTL when `mirror_rtl` is true.
pub(crate) fn glyph_from_down(
    icon_glyph: &'static Icon,
    open: bool,
    size: f32,
    mirror_rtl: bool,
) -> El {
    let mut arrow = icon(icon_glyph, size)
        .key("disclosure-chevron")
        .icon_rotation(if open { 0.0 } else { -FRAC_PI_2 })
        .motion(spring())
        .a11y_hidden();
    if mirror_rtl {
        arrow = arrow.mirror_in_rtl();
    }
    arrow
}

/// Animated 180° selector chevron (`v` → `^`) for combobox/select triggers and dock toggles.
pub(crate) fn selector_chevron(open: bool, size: f32) -> El {
    icon(&crate::workspace_tree::icons::CHEVRON_DOWN, size)
        .key("selector-chevron")
        .icon_rotation(if open { PI } else { 0.0 })
        .motion(spring())
        .a11y_hidden()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Color, Cx, Direction, Env, Runtime, col, el, render::KIND_GLYPH};

    #[derive(Clone, Copy)]
    enum Variant {
        Right { mirror_rtl: bool },
        Down { mirror_rtl: bool },
        Selector,
    }

    struct Toggle {
        open: bool,
        variant: Variant,
        rtl: bool,
        instant_parent: bool,
        sibling_body: bool,
    }

    fn render(s: &Toggle, cx: &mut Cx<Toggle>) -> El {
        layout::render_with_dark(cx, true, |_| {
            let arrow = match s.variant {
                Variant::Right { mirror_rtl } => glyph(
                    &crate::workspace_tree::icons::CHEVRON_RIGHT,
                    s.open,
                    14.0,
                    mirror_rtl,
                )
                .color(Color::WHITE),
                Variant::Down { mirror_rtl } => {
                    glyph_from_down(kit(true).glyph.triangle_down, s.open, 13.0, mirror_rtl)
                        .color(Color::WHITE)
                }
                Variant::Selector => selector_chevron(s.open, 12.0).color(Color::WHITE),
            };
            let mut root = col().size(120.0, 120.0).child(arrow);
            if s.sibling_body {
                if s.open {
                    root = root.child(el().key("body").size(100.0, 40.0));
                }
                root = root.child(el().key("after").size(100.0, 20.0));
            }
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
    fn disclosure_chevron_springs_both_ways_and_snaps_on_first_frame_under_reduced_motion() {
        for reduced in [false, true] {
            // Mount closed -> open -> close.
            let mut rt = Runtime::new(
                Toggle {
                    open: false,
                    variant: Variant::Right { mirror_rtl: false },
                    rtl: false,
                    instant_parent: false,
                    sibling_body: false,
                },
                render,
                (120.0, 120.0),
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
            if reduced {
                assert!(
                    (glyph_turn(&rt) - FRAC_PI_2).abs() < 1e-4,
                    "reduced motion snaps open on frame 1: {}",
                    glyph_turn(&rt)
                );
            } else {
                rt.frame(1.0 / 60.0);
                let mid = glyph_turn(&rt);
                assert!(
                    mid > 0.05 && mid < FRAC_PI_2 - 0.05,
                    "opening chevron springs smoothly through intermediate angles: {mid}"
                );
                for _ in 0..18 {
                    rt.frame(1.0 / 60.0);
                    assert!(
                        glyph_turn(&rt) <= FRAC_PI_2 + 1e-3,
                        "critically damped disclosure chevron must not overshoot"
                    );
                }
                assert!(
                    (glyph_turn(&rt) - FRAC_PI_2).abs() < 5e-3,
                    "chevron settles open: {}",
                    glyph_turn(&rt)
                );
            }

            // Mount open -> close (proves closing works directly from an open mount).
            let mut open_mount = Runtime::new(
                Toggle {
                    open: true,
                    variant: Variant::Right { mirror_rtl: false },
                    rtl: false,
                    instant_parent: false,
                    sibling_body: false,
                },
                render,
                (120.0, 120.0),
                Env::new(true, 1.0),
            );
            open_mount.set_system_reduced_motion(reduced);
            open_mount.frame(0.0);
            assert!(
                (glyph_turn(&open_mount) - FRAC_PI_2).abs() < 1e-4,
                "open chevron mounts already turned without animating in"
            );
            open_mount.update(|s, _| s.open = false);
            open_mount.frame(1.0 / 60.0);
            if reduced {
                assert!(
                    glyph_turn(&open_mount).abs() < 1e-4,
                    "reduced motion snaps closed on frame 1: {}",
                    glyph_turn(&open_mount)
                );
            } else {
                open_mount.frame(1.0 / 60.0);
                let mid = glyph_turn(&open_mount);
                assert!(
                    mid > 0.05 && mid < FRAC_PI_2 - 0.05,
                    "closing chevron springs smoothly back toward 0: {mid}"
                );
                for _ in 0..18 {
                    open_mount.frame(1.0 / 60.0);
                    assert!(
                        glyph_turn(&open_mount) >= -1e-3,
                        "critically damped closing chevron must not overshoot below 0"
                    );
                }
                assert!(
                    glyph_turn(&open_mount).abs() < 5e-3,
                    "closing chevron settles back to 0: {}",
                    glyph_turn(&open_mount)
                );
            }
        }
    }

    #[test]
    fn disclosure_glyphs_respect_rtl_policy_and_preserve_down_glyph_when_open() {
        let mut rtl_mirrored = Runtime::new(
            Toggle {
                open: true,
                variant: Variant::Right { mirror_rtl: true },
                rtl: true,
                instant_parent: false,
                sibling_body: false,
            },
            render,
            (120.0, 120.0),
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
                variant: Variant::Right { mirror_rtl: false },
                rtl: true,
                instant_parent: false,
                sibling_body: false,
            },
            render,
            (120.0, 120.0),
            Env::new(true, 1.0),
        );
        rtl_fixed.frame(0.0);
        assert!(
            (glyph_turn(&rtl_fixed) - FRAC_PI_2).abs() < 1e-4,
            "non-mirrored RTL open chevron preserves +90 deg turn: {}",
            glyph_turn(&rtl_fixed)
        );

        // Down-pointing glyph starts at -90 deg (LTR) or +90 deg (RTL) when closed, and 0 when open.
        let mut down_ltr = Runtime::new(
            Toggle {
                open: false,
                variant: Variant::Down { mirror_rtl: true },
                rtl: false,
                instant_parent: false,
                sibling_body: false,
            },
            render,
            (120.0, 120.0),
            Env::new(true, 1.0),
        );
        down_ltr.frame(0.0);
        assert!((glyph_turn(&down_ltr) + FRAC_PI_2).abs() < 1e-4);
        down_ltr.update(|s, _| s.open = true);
        down_ltr.frame(1.0 / 60.0);
        down_ltr.frame(1.0 / 60.0);
        let mid = glyph_turn(&down_ltr);
        assert!(mid > -FRAC_PI_2 + 0.05 && mid < -0.05);

        let mut down_rtl = Runtime::new(
            Toggle {
                open: false,
                variant: Variant::Down { mirror_rtl: true },
                rtl: true,
                instant_parent: false,
                sibling_body: false,
            },
            render,
            (120.0, 120.0),
            Env::new(true, 1.0),
        );
        down_rtl.frame(0.0);
        assert!(
            (glyph_turn(&down_rtl) - FRAC_PI_2).abs() < 1e-4,
            "RTL closed down-glyph points left (+90 deg): {}",
            glyph_turn(&down_rtl)
        );
    }

    #[test]
    fn instant_changes_container_snaps_sibling_layout_while_chevron_still_springs() {
        let mut rt = Runtime::new(
            Toggle {
                open: false,
                variant: Variant::Right { mirror_rtl: false },
                rtl: false,
                instant_parent: true,
                sibling_body: true,
            },
            render,
            (120.0, 120.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let after_closed_y = rt.find("after").expect("after row").1;

        rt.update(|s, _| s.open = true);
        rt.frame(1.0 / 60.0);
        let after_open_y = rt.find("after").expect("after row").1;
        assert!(
            ((after_open_y - after_closed_y) - 40.0).abs() < 0.5,
            "sibling row snaps immediately by +40pt under instant_changes: {after_closed_y} -> {after_open_y}"
        );
        let turn_f1 = glyph_turn(&rt);
        assert!(
            turn_f1 > 0.02 && turn_f1 < FRAC_PI_2 - 0.05,
            "chevron still springs mid-turn on frame 1 while layout snapped: {turn_f1}"
        );

        // Collapsing also snaps the sibling row back immediately while the chevron turns back.
        for _ in 0..20 {
            rt.frame(1.0 / 60.0);
        }
        rt.update(|s, _| s.open = false);
        rt.frame(1.0 / 60.0);
        let after_reclosed_y = rt.find("after").expect("after row").1;
        assert!(
            (after_reclosed_y - after_closed_y).abs() < 0.5,
            "sibling row snaps back immediately on collapse: {after_reclosed_y} vs {after_closed_y}"
        );
        let close_f1 = glyph_turn(&rt);
        assert!(
            close_f1 > 0.05 && close_f1 < FRAC_PI_2 - 0.02,
            "chevron still springs mid-turn on collapse frame 1: {close_f1}"
        );
    }

    #[test]
    fn selector_chevron_rotates_180_degrees_both_ways_and_snaps_under_reduced_motion() {
        for reduced in [false, true] {
            let mut rt = Runtime::new(
                Toggle {
                    open: false,
                    variant: Variant::Selector,
                    rtl: false,
                    instant_parent: false,
                    sibling_body: false,
                },
                render,
                (120.0, 120.0),
                Env::new(true, 1.0),
            );
            rt.set_system_reduced_motion(reduced);
            rt.frame(0.0);
            assert!(glyph_turn(&rt).abs() < 1e-4);

            rt.update(|s, _| s.open = true);
            rt.frame(1.0 / 60.0);
            if reduced {
                assert!((glyph_turn(&rt) - PI).abs() < 1e-4);
            } else {
                rt.frame(1.0 / 60.0);
                let mid = glyph_turn(&rt);
                assert!(
                    mid > 0.1 && mid < PI - 0.1,
                    "selector chevron springs toward 180 deg: {mid}"
                );
                for _ in 0..18 {
                    rt.frame(1.0 / 60.0);
                }
                assert!(
                    (glyph_turn(&rt) - PI).abs() < 1e-2,
                    "selector chevron settles at 180 deg: {}",
                    glyph_turn(&rt)
                );
            }

            rt.update(|s, _| s.open = false);
            rt.frame(1.0 / 60.0);
            if reduced {
                assert!(glyph_turn(&rt).abs() < 1e-4);
            } else {
                rt.frame(1.0 / 60.0);
                let closing = glyph_turn(&rt);
                assert!(
                    closing > 0.1 && closing < PI - 0.1,
                    "selector chevron springs back to 0 deg: {closing}"
                );
                for _ in 0..18 {
                    rt.frame(1.0 / 60.0);
                }
                assert!(
                    glyph_turn(&rt).abs() < 1e-2,
                    "selector chevron settles back at 0 deg: {}",
                    glyph_turn(&rt)
                );
            }
        }
    }
}
