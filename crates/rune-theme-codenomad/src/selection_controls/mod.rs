//! Shared kit-backed switches, checkboxes, and radio controls for CodeNomad Rune.
//!
//! Geometry follows AGENTS.md:
//! - Activation switches use a rounded capsule track and circular thumb (`rune_kit::Switch`).
//! - Radio indicators are circular (`16×16` ring, `8×8` inner dot).
//! - Checkbox indicators are square (`16×16`, `kit.radius.sm == 0.0`).
//!
//! Accessibility, focusability, disabled handler stripping, and Space/Enter activation come from
//! `rune_kit` / `rune_kit::headless`.

mod checkbox;
mod radio;
#[cfg(test)]
mod tests;

pub use checkbox::Checkbox;
pub(crate) use checkbox::wire_checkbox_card;
pub(crate) use radio::wire_radio_card;
pub use radio::{Radio, RadioGroup};

use crate::{Length, kit, layout, tokens};
use rune::{Color, Cursor, El, Spring, Tx, el, icon};
use rune_kit::{Acts, ControlSize};

/// Shared outer dimension for square checkbox and circular radio indicators.
pub const INDICATOR_SIZE: f32 = 16.0;
/// Standalone hit target side for table/form checkbox cells on desktop.
pub const CHECKBOX_CELL_SIZE: f32 = 20.0;
/// Standalone hit target side for inline sidebar row selection checkboxes on desktop.
pub const ROW_CHECKBOX_SIZE: f32 = 20.0;

/// High-visibility contour for unchecked checkboxes and radios across dark and light palettes.
pub(crate) fn unchecked_border(dark: bool, color: &dyn Fn(&str) -> Color) -> Color {
    crate::palettes::mix_oklab_color(
        color("text-secondary"),
        if dark { 0.62 } else { 0.50 },
        color("border-strong"),
    )
}

/// Default square checkbox indicator driven by `kit.metrics.checkbox` ([`rune_kit::CheckboxColors`]).
pub fn checkbox_indicator(checked: bool, indeterminate: bool, disabled: bool) -> El {
    let dark = layout::dark();
    let t = tokens(dark);
    let k = kit(dark);
    let on = checked || indeterminate;
    let cb = k
        .metrics
        .checkbox
        .unwrap_or_else(|| rune_kit::CheckboxColors::kit(&k));
    let (fill, border, mark) = if on {
        (cb.fill, cb.border, cb.mark)
    } else {
        (
            cb.unchecked_fill
                .unwrap_or_else(|| t.color("surface-field")),
            cb.unchecked_border
                .unwrap_or_else(|| unchecked_border(dark, &|key| t.color(key))),
            cb.mark,
        )
    };
    let glyph = if indeterminate {
        k.glyph.dash
    } else {
        k.glyph.check
    };
    let mut indicator = el()
        .key("indicator")
        .size(cb.size, cb.size)
        .center()
        .radius(cb.radius)
        .fill(fill)
        .motion(Spring::NONE)
        .child(
            icon(glyph, 10.0)
                .key("mark")
                .color(mark)
                .opacity(if on { 1.0 } else { 0.0 }),
        )
        .a11y_hidden();
    if cb.border_width > 0.0 {
        indicator = indicator.border(cb.border_width, border).border_layout();
    }
    k.disabled_dim(indicator, disabled)
}

/// Resolved flat [`rune_kit::RadioLook`] for CodeNomad (`16×16` ring, `8×8` inner dot, 1px rim).
pub(crate) fn radio_look(dark: bool, k: &rune_kit::Kit) -> rune_kit::RadioLook {
    k.metrics.radio_look.unwrap_or_else(|| {
        let t = tokens(dark);
        let accent = t.color("accent-primary");
        rune_kit::RadioLook {
            size: INDICATOR_SIZE,
            dot_size: INDICATOR_SIZE * 0.5,
            border_width: 1.0,
            unchecked_fill: Some(t.color("surface-field")),
            unchecked_border: Some(unchecked_border(dark, &|key| t.color(key))),
            checked_fill: Some(accent),
            checked_border: Some(accent),
            dot_fill: Some(k.c.knob_on),
            ..rune_kit::RadioLook::flat(k)
        }
    })
}

/// Default circular radio indicator driven by [`rune_kit::RadioLook`] (`16×16` ring, `8×8` dot).
pub fn radio_indicator(selected: bool, disabled: bool) -> El {
    let dark = layout::dark();
    let k = kit(dark);
    let look = radio_look(dark, &k);
    let (fill, border) = if selected {
        (
            look.checked_fill.unwrap_or(k.c.bg_accent),
            look.checked_border.unwrap_or(k.c.border_strong),
        )
    } else {
        (
            look.unchecked_fill.unwrap_or(k.c.surface_base),
            look.unchecked_border.unwrap_or(k.c.border_strong),
        )
    };
    let mark = look.dot_fill.unwrap_or(k.c.knob_on);
    let mut indicator = el()
        .key("indicator")
        .size(look.size, look.size)
        .center()
        .radius(look.size * 0.5)
        .fill(fill)
        .motion(Spring::NONE)
        .child(
            el().key("mark")
                .size(look.dot_size, look.dot_size)
                .radius(look.dot_size * 0.5)
                .fill(mark)
                .opacity(if selected { 1.0 } else { 0.0 }),
        )
        .a11y_hidden();
    if look.border_width > 0.0 {
        indicator = indicator.border(look.border_width, border).border_layout();
    }
    k.disabled_dim(indicator, disabled)
}

/// Size tier for kit-backed activation switches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchSize {
    /// Standard lone-setting switch (`ControlSize::Regular`: 36×24 capsule track).
    #[default]
    Regular,
    /// Compact status-panel switch (`ControlSize::Small`: 32×20 capsule track).
    Compact,
}

/// Semantic active color tone for activation switches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwitchTone {
    /// Primary accent fill (Settings, MCP, Integrations).
    #[default]
    Accent,
    /// Success green fill (plain OpenCode plugins).
    Success,
}

/// Unified kit-backed activation switch (`role="switch"`, Space + Enter activation, round capsule).
pub struct Switch {
    label: String,
    description: Option<String>,
    checked: bool,
    disabled: bool,
    size: SwitchSize,
    tone: SwitchTone,
    acts: Acts,
}

impl Switch {
    pub fn new(label: impl Into<String>, checked: bool) -> Self {
        Self {
            label: label.into(),
            description: None,
            checked,
            disabled: false,
            size: SwitchSize::Regular,
            tone: SwitchTone::Accent,
            acts: Acts::default(),
        }
    }

    /// Compact switch metrics (`ControlSize::Small`) for dense status rows (MCP, Plugins).
    pub fn compact(mut self) -> Self {
        self.size = SwitchSize::Compact;
        self
    }

    pub fn tone(mut self, tone: SwitchTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(f);
        self
    }

    pub fn on_toggle_tx<S: 'static>(mut self, f: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(f);
        self
    }

    pub fn build(self) -> El {
        let dark = layout::dark();
        let t = tokens(dark);
        let control_size = match self.size {
            SwitchSize::Regular => ControlSize::Regular,
            SwitchSize::Compact => ControlSize::Small,
        };
        let sw = rune_kit::Switch::new(self.checked)
            .control_size(control_size)
            .label(self.label)
            .hide_label()
            .disabled(self.disabled);
        let base_kit = kit(dark);
        let built = match self.tone {
            SwitchTone::Accent => sw.build(&base_kit),
            SwitchTone::Success => {
                let mut success_kit = (*base_kit).clone();
                let green = t.color("status-success");
                success_kit.c.bg_accent = green;
                success_kit.c.contrast_hover = green;
                success_kit.c.knob_on = t.color("text-on-success");
                if let Some(look) = &mut success_kit.metrics.switch_look {
                    look.track_border_on = green;
                }
                sw.build(&success_kit)
            }
        };
        let mut out = self
            .acts
            .apply(built, !self.disabled)
            .motion(Spring::NONE)
            .cursor(if self.disabled {
                Cursor::Default
            } else {
                Cursor::Pointer
            });
        if let Some(desc) = self.description {
            out = out.description(desc);
        }
        if layout::touch_controls() {
            let side = t.length(Length::TouchTarget).px();
            out = out.min_w(side).min_h(side).center();
        }
        out
    }
}
