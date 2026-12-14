//! Shared animated disclosure and selector chevrons matching Solid `.disclosure-chevron`
//! and `.selector-trigger-icon` (`transition: transform 150ms ease`, reduced-motion snap).

use crate::{icon_button::IconButton, kit, layout, workspace_tree::icons};
use rune::{El, Spring, icon};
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
    IconButton::disclosure(&icons::CHEVRON_RIGHT, label, open)
        .neutral_treatment()
        .custom_glyph(chevron(open, size))
}

/// Animated 180° selector chevron (`v` → `^`) for combobox/select triggers and dock toggles.
pub(crate) fn selector_chevron(open: bool, size: f32) -> El {
    icon(&icons::CHEVRON_DOWN, size)
        .key("selector-chevron")
        .icon_rotation(if open { PI } else { 0.0 })
        .motion(spring())
        .a11y_hidden()
}
