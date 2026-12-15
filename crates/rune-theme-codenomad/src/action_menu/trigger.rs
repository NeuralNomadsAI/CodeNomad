//! Shared menu trigger control built on [`IconButton::disclosure`] with honest menu semantics.
use crate::icon_button::{IconButton, IconButtonSurface};
use rune::{El, HasPopup, Icon, Tx};
use rune_kit::ControlSize;
use std::rc::Rc;

/// Standard size tier for an in-window menu trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TriggerSize {
    /// Compact row or inline trigger (`ControlSize::Small`).
    #[default]
    Compact,
    /// Toolbar trigger (`ControlSize::Regular` on desktop, `ControlSize::Large` on touch).
    Toolbar { touch: bool },
}

/// Shared builder for `…` overflow and in-window menu triggers.
///
/// Always uses [`IconButton::disclosure`] (for expanded state and the shared open toggle tint)
/// plus [`HasPopup::Menu`] and `aria-controls` linking the trigger to its menu surface.
pub struct MenuTrigger {
    glyph: &'static Icon,
    label: String,
    help: Option<String>,
    use_label_as_help: bool,
    description: Option<String>,
    size: TriggerSize,
    dimensions: Option<(f32, f32)>,
    icon_size: Option<f32>,
    surface: IconButtonSurface,
    radius: Option<f32>,
    disabled: bool,
    disabled_opacity: Option<f32>,
    focus_ring_role: Option<&'static str>,
    no_focus_ring: bool,
    no_motion: bool,
}

impl MenuTrigger {
    /// Compact `…` overflow trigger (`ControlSize::Small`, ghost surface).
    pub fn compact(label: impl Into<String>) -> Self {
        Self {
            glyph: &crate::icons::MORE_HORIZONTAL,
            label: label.into(),
            help: None,
            use_label_as_help: true,
            description: None,
            size: TriggerSize::Compact,
            dimensions: None,
            icon_size: None,
            surface: IconButtonSurface::Ghost,
            radius: None,
            disabled: false,
            disabled_opacity: None,
            focus_ring_role: None,
            no_focus_ring: false,
            no_motion: false,
        }
    }

    /// Toolbar `…` overflow trigger (`ControlSize::Regular` desktop, `ControlSize::Large` touch).
    pub fn toolbar(label: impl Into<String>, touch: bool) -> Self {
        Self {
            size: TriggerSize::Toolbar { touch },
            ..Self::compact(label)
        }
    }

    pub fn glyph(mut self, glyph: &'static Icon) -> Self {
        self.glyph = glyph;
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self.use_label_as_help = false;
        self
    }

    pub fn no_help(mut self) -> Self {
        self.help = None;
        self.use_label_as_help = false;
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub(crate) fn size(mut self, side: f32) -> Self {
        self.dimensions = Some((side, side));
        self
    }

    pub(crate) fn dimensions(mut self, width: f32, height: f32) -> Self {
        self.dimensions = Some((width, height));
        self
    }

    pub(crate) fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = Some(size);
        self
    }

    pub fn surface(mut self, surface: IconButtonSurface) -> Self {
        self.surface = surface;
        self
    }

    /// Bordered control chrome (`surface-control` fill with 1px `"border-base"` border).
    pub fn bordered(mut self) -> Self {
        self.surface = IconButtonSurface::Bordered {
            fill_role: "surface-control",
            border_width: 1.0,
        };
        self
    }

    pub(crate) fn radius(mut self, radius: f32) -> Self {
        self.radius = Some(radius);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn disabled_opacity(mut self, opacity: f32) -> Self {
        self.disabled_opacity = Some(opacity);
        self
    }

    pub(crate) fn focus_ring_role(mut self, role: &'static str) -> Self {
        self.focus_ring_role = Some(role);
        self
    }

    pub(crate) fn no_focus_ring(mut self) -> Self {
        self.no_focus_ring = true;
        self
    }

    pub fn no_motion(mut self) -> Self {
        self.no_motion = true;
        self
    }

    pub(crate) fn is_disabled(&self) -> bool {
        self.disabled
    }

    /// Builds the disclosure trigger button with `HasPopup::Menu` and optional `aria-controls`.
    pub fn build(self, open: bool, menu_key: Option<&str>) -> El {
        let mut button =
            IconButton::<()>::disclosure(self.glyph, self.label, open && !self.disabled)
                .surface(self.surface)
                .disabled(self.disabled);
        button = match self.dimensions {
            Some((width, height)) => button.dimensions(width, height),
            None => match self.size {
                TriggerSize::Compact => button.control_size(ControlSize::Small),
                TriggerSize::Toolbar { touch } => button.touch_size(touch),
            },
        };
        if let Some(icon_size) = self.icon_size {
            button = button.icon_size(icon_size);
        }
        if let Some(radius) = self.radius {
            button = button.radius(radius);
        }
        if !self.use_label_as_help {
            button = match self.help {
                Some(help) => button.help(help),
                None => button.no_help(),
            };
        }
        if let Some(description) = self.description {
            button = button.description(description);
        }
        if let Some(opacity) = self.disabled_opacity {
            button = button.disabled_opacity(opacity);
        }
        if self.no_focus_ring {
            button = button.no_focus_ring();
        } else if let Some(role) = self.focus_ring_role {
            button = button.focus_ring_role(role);
        }
        let mut el = button.build().has_popup(HasPopup::Menu);
        if let Some(menu_key) = menu_key {
            el = el.controls(menu_key);
        }
        if self.no_motion {
            el = el
                .motion(rune::Spring::NONE)
                .hover_motion(rune::Anim::INSTANT, rune::Anim::INSTANT)
                .press_motion(rune::Anim::INSTANT, rune::Anim::INSTANT);
        }
        el
    }
}

/// Wires pointer toggle (group focus) and keyboard opening (Down/Enter -> first, Up -> last)
/// onto a built menu trigger element.
pub fn wire_trigger<S: 'static>(
    control: El,
    first: Option<String>,
    last: Option<String>,
    change: impl Fn(&mut S, bool, &mut Tx) -> bool + 'static,
) -> El {
    let change = Rc::new(change);
    let press = change.clone();
    let pressed_first = first.clone();
    control
        .on_press(move |s: &mut S, tx: &mut rune::Tx| {
            if press(s, true, tx)
                && (tx.by_keys() || tx.press_point().is_none())
                && let Some(first) = &pressed_first
            {
                tx.focus(first, true);
                tx.scroll_into_view(first);
            }
        })
        .on_key(move |s, event, tx| {
            let target = match event.key {
                rune::Key::Down | rune::Key::Enter => &first,
                rune::Key::Up => &last,
                _ => return false,
            };
            if event.mods != rune::Mods::default() {
                return false;
            }
            if !tx.key_repeat()
                && change(s, false, tx)
                && let Some(target) = target
            {
                tx.focus(target, true);
                tx.scroll_into_view(target);
            }
            true
        })
}

/// Builds and wires a controlled [`MenuTrigger`] when the caller owns its open state outside
/// [`super::State`] (for example session header, Missions toolbar, or Status plugins).
pub fn trigger_view<S: 'static>(
    trigger: MenuTrigger,
    open: bool,
    trigger_key: &str,
    menu_key: &str,
    first: Option<String>,
    last: Option<String>,
    change: impl Fn(&mut S, bool, &mut Tx) -> bool + 'static,
) -> El {
    if trigger.is_disabled() {
        return trigger.build(false, Some(menu_key)).key(trigger_key);
    }
    wire_trigger(
        trigger.build(open, Some(menu_key)).key(trigger_key),
        first,
        last,
        change,
    )
}
