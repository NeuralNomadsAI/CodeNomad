//! Shared animated disclosure and selector chevrons matching Solid `.disclosure-chevron`
//! and `.selector-trigger-icon` (`transition: transform 150ms ease`, reduced-motion snap).

use crate::{
    TextRole,
    icon_button::IconButton,
    kit,
    layout::{self, Layout},
    tokens,
    workspace_tree::icons,
};
use rune::{El, Spring, Tx, el, icon, row, text};
use rune_kit::{Select, SelectOption, headless};
use std::f32::consts::{FRAC_PI_2, PI};

/// Critically-damped spring driven by `.disclosure-chevron`'s generated CSS duration token.
fn spring() -> Spring {
    kit(layout::dark()).motion.disclosure
}

/// Animated 90° disclosure chevron (`>` → `v`), keeping Solid's default non-mirrored RTL turn.
pub(crate) fn chevron(open: bool, size: f32) -> El {
    icon(&icons::CHEVRON_RIGHT, size)
        .key("disclosure-chevron")
        .icon_rotation(if open { FRAC_PI_2 } else { 0.0 })
        .motion(spring())
        .a11y_hidden()
}

/// Animated 90° disclosure chevron (`>` → `v`) mirrored in RTL (closed points left, open points down).
pub(crate) fn chevron_rtl(open: bool, size: f32) -> El {
    chevron(open, size).mirror_in_rtl()
}

pub(crate) fn transcript_chevron(open: bool) -> El {
    chevron_rtl(open, 12.0).color(kit(layout::dark()).c.icon_muted)
}

pub(crate) fn button<S: 'static>(label: &str, open: bool, size: f32) -> IconButton<S> {
    arrow_button(label, open, chevron(open, size))
}

pub(crate) fn selector_button<S: 'static>(label: &str, open: bool, size: f32) -> IconButton<S> {
    arrow_button(label, open, selector_chevron(open, size))
}

fn arrow_button<S: 'static>(label: &str, open: bool, arrow: El) -> IconButton<S> {
    IconButton::disclosure(&icons::CHEVRON_RIGHT, label, open)
        .neutral_treatment()
        .custom_glyph(arrow)
}

/// Animated 180° selector chevron (`v` → `^`) for combobox/select triggers and dock toggles.
pub(crate) fn selector_chevron(open: bool, size: f32) -> El {
    icon(&icons::CHEVRON_DOWN, size)
        .key("selector-chevron")
        .icon_rotation(if open { PI } else { 0.0 })
        .motion(spring())
        .a11y_hidden()
}

/// CodeNomad trigger chrome, with the same headless trigger and Kit listbox used by Kit Select.
#[allow(clippy::too_many_arguments)]
pub(crate) fn field_select<S: 'static>(
    key: &str,
    labels: &[String],
    current: Option<&str>,
    name: &str,
    width: f32,
    height: Option<f32>,
    menu_width: f32,
    value_role: &str,
    open: bool,
    disabled: bool,
    toggle: impl Fn(&mut S) + 'static,
    close: impl Fn(&mut S) + 'static,
    choose: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    overlays: &mut Vec<El>,
) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let open = open && !disabled;
    let focus = k.c.border_focus;
    let value_ink = current.map_or(k.c.text_faint, |_| t.color(value_role));
    let size = k
        .metrics
        .select
        .unwrap_or_else(|| rune_kit::SelectMetrics::kit(&k));
    let trigger = row()
        .center_y()
        .w(width)
        .h(height.unwrap_or_else(|| k.text_size(28.0)))
        .pl(8.0)
        .pr(6.0)
        .gap(8.0)
        .radius(k.radius.md)
        .fill(t.color("surface-control"))
        .child(
            text(current.unwrap_or_default())
                .font(t.text(TextRole::Small))
                .color(value_ink)
                .truncate()
                .remaining()
                .a11y_hidden(),
        )
        .child(
            el().size(size.chevron_box, size.chevron_box)
                .center()
                .child(selector_chevron(open, size.chevron).color(t.color("text-muted")))
                .a11y_hidden(),
        );
    let trigger = k.elevate(trigger, k.elevation.input());
    let trigger = if open {
        trigger.no_focus_ring()
    } else {
        k.apply_hover_motion(
            trigger
                .focus_within_ring(1.0, -1.0, focus)
                .focus_within_flat()
                .hover(k.c.hover),
        )
    };
    if open {
        let mut menu_kit = k.clone();
        menu_kit.c.layer_01 = t.color("surface-overlay");
        menu_kit.c.text_base = t.color("text-primary");
        menu_kit.ty.ui_compact = t.text(TextRole::Body);
        Select::new(key, labels)
            .current(current)
            .label(name)
            .menu_width(menu_width)
            .open(true)
            .on_close(close)
            .on_choose(choose.clone())
            .build_overlay(&menu_kit, overlays);
    }
    headless::Select::new(key)
        .options(labels.iter().map(|label| SelectOption::new(label, label)))
        .current(current)
        .match_current_by_id(false)
        .label(name)
        .open(open)
        .disabled(disabled)
        .step_closed(true)
        .on_toggle(toggle)
        .on_choose(choose)
        .trigger(k.disabled_dim(trigger, disabled))
        .build_trigger()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Color, Cx, Direction, Env, Runtime, col, el, render::KIND_GLYPH};

    #[derive(Clone, Copy)]
    enum Variant {
        Right { mirror_rtl: bool },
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
                Variant::Right { mirror_rtl: true } => {
                    chevron_rtl(s.open, 14.0).color(Color::WHITE)
                }
                Variant::Right { mirror_rtl: false } => chevron(s.open, 14.0).color(Color::WHITE),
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
    fn disclosure_glyphs_respect_rtl_mirror_policy() {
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
