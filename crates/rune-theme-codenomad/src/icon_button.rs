//! Single procedural icon-button builder for CodeNomad Rune.
//!
//! Commands use neutral rollover ink, close and destructive commands rest neutral and use light ink
//! on red hover and press fills, and stateful controls use accent ink when inactive and the shared
//! accent fill when active.
//!
//! Geometry, surface fill, border, RTL mirroring, disabled state, keyboard activation, and
//! reveal-on-row-hover isolation are orthogonal options rather than separate templates.
use crate::{
    Length, Space, kit,
    layout::{self, enter_action},
    primitives::{TxAction, enter_or_space_action},
    tokens,
};
use rune::{Color, El, Icon, Tx, icon, row};
use rune_kit::{ControlSize, CopyButton, IconButton as KitIconButton, IconButtonVariant};
use std::rc::Rc;

const ICON_PLATE_INSET: f32 = 4.0;
const ICON_PLATE_RADIUS: f32 = 6.0;

/// The role and state of an interactive control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonIntent {
    Action,
    Toggle(ToggleKind),
    Selection(SelectionRole, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToggleKind {
    Value(bool),
    Disclosure(bool),
    Favorite(bool),
}

impl ButtonIntent {
    pub(crate) const fn value_toggle(active: Option<bool>) -> Self {
        match active {
            Some(on) => Self::Toggle(ToggleKind::Value(on)),
            None => Self::Action,
        }
    }

    fn apply(self, el: El) -> El {
        match self {
            Self::Action => el.role("button"),
            Self::Toggle(ToggleKind::Value(on) | ToggleKind::Favorite(on)) => {
                el.role("button").checked(on)
            }
            Self::Toggle(ToggleKind::Disclosure(open)) => el.role("button").expanded(open),
            Self::Selection(role, selected) => role.apply(el, selected),
        }
    }

    fn template(self) -> IconButtonTemplate {
        match self {
            Self::Action | Self::Toggle(ToggleKind::Favorite(_)) => IconButtonTemplate::Action,
            Self::Toggle(ToggleKind::Value(on) | ToggleKind::Disclosure(on))
            | Self::Selection(_, on) => IconButtonTemplate::Accent(on),
        }
    }
}

/// Paint only. The intent owns accessible role and state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IconButtonTemplate {
    Action,
    Accent(bool),
    /// Close or destructive action: muted at rest, light ink on red on hover and press.
    Danger,
}

/// Exclusive choices use the item role of their containing group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelectionRole {
    Option,
    Radio,
    Tab,
    TreeItem,
}

impl SelectionRole {
    pub fn apply(self, el: El, selected: bool) -> El {
        match self {
            Self::Option => el.role("option").checked(selected),
            Self::Radio => el.role("radio").checked(selected),
            Self::Tab => el.role("tab").checked(selected),
            Self::TreeItem => el.role("treeitem").focus_selected(selected),
        }
    }
}

/// Idle container chrome for an icon button. Does not change hover/press/toggle semantics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum IconButtonSurface {
    /// Transparent at rest.
    Ghost,
    /// Solid semantic surface token at rest (e.g. `"new-tab-bg"`, `"surface-canvas"`).
    Fill(&'static str),
}

impl IconButtonSurface {
    fn idle_fill(self, t: &crate::Tokens) -> Color {
        match self {
            Self::Ghost => Color::TRANSPARENT,
            Self::Fill(role) => t.color(role),
        }
    }
}

/// Shared sizing, surface, and interaction profiles for comparable icon buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconButtonProfile {
    /// Inline 20×20 / 12 px row action (session rows, worktree picker actions).
    RowInline,
    /// Compact 24×24 / 14 px ghost action (Status panel, Background Shells, notice header);
    /// expands to `TouchTarget` when touch controls are active.
    Compact,
    /// Compact 24×24 / 14 px bordered control action (`surface-control`, 1 px border;
    /// Plugins and Integrations toolbars, sidebar select-all); expands to `TouchTarget` in touch mode.
    CompactBordered,
    /// Standard 26×26 / 14 px ghost toolbar icon (`ControlSize::Small`; Missions toolbars,
    /// Transcript message/tool actions, Git/Agent inline actions, Settings row removals).
    Toolbar,
    /// Standard 26×26 / 14 px bordered canvas toolbar icon (`surface-canvas`, 1 px border;
    /// Document reader toolbar, Git diff header toolbar, Git panel refresh).
    CanvasToolbar,
    /// Control-height bordered tool button (`surface-control`, 1 px border, 16 px glyph;
    /// Settings toolbars, Saved servers, Data profiles, Web Preview navigation, Launcher connect).
    ControlToolbar,
    /// Panel or session header ghost button (`ControlSize::Regular` on desktop,
    /// `ControlSize::Large` on touch).
    Header { touch: bool },
    /// Floating utility window top-toolbar button (`windowIcon` on desktop, `TouchTarget` on touch),
    /// matching `window_control::close_button(CloseKind::Window)`.
    Window,
}

impl IconButtonProfile {
    /// Resolves `(width, height, icon_size, radius)` for this profile under `dark` and current
    /// touch-control state.
    pub(crate) fn metrics(self, dark: bool) -> (f32, f32, f32, f32) {
        let t = tokens(dark);
        match self {
            Self::RowInline => (20.0, 20.0, 12.0, 0.0),
            Self::Compact | Self::CompactBordered => {
                let side = if layout::touch_controls() {
                    t.length(Length::TouchTarget).px()
                } else {
                    t.length(Length::ControlSmall).px()
                };
                (side, side, t.length(Length::Icon).px(), 0.0)
            }
            Self::Toolbar | Self::CanvasToolbar => {
                let side = t.length(Length::IconButton).px();
                (side, side, t.length(Length::Icon).px(), 0.0)
            }
            Self::ControlToolbar => {
                let side = t.length(Length::Control).px();
                (side, side, t.space(Space::Lg).px(), 0.0)
            }
            Self::Header { touch } => {
                let k = kit(dark);
                let metrics = k
                    .metrics
                    .icon_button
                    .as_ref()
                    .expect("theme kit icon_button metrics");
                let m = if touch {
                    metrics.large
                } else {
                    metrics.regular
                };
                (m.size, m.size, m.icon, m.radius)
            }
            Self::Window => {
                let (w, h) = if layout::touch_controls() {
                    let side = t.length(Length::TouchTarget).px();
                    (side, side)
                } else {
                    (
                        t.metric("windowIcon", "width").px(),
                        t.metric("windowIcon", "height").px(),
                    )
                };
                (
                    w,
                    h,
                    t.metric("windowIconGlyph", "width").px(),
                    t.metric("windowIcon", "borderRadius").px(),
                )
            }
        }
    }
}

/// Shared procedural builder for icon-only buttons across CodeNomad Rune.
pub struct IconButton<S: 'static> {
    glyph: &'static Icon,
    custom_glyph: Option<El>,
    label: String,
    help: Option<String>,
    use_label_as_help: bool,
    description: Option<String>,
    intent: ButtonIntent,
    template: IconButtonTemplate,
    surface: IconButtonSurface,
    flush_plate: bool,
    profile: Option<IconButtonProfile>,
    control_size: Option<ControlSize>,
    dimensions: Option<(f32, f32)>,
    icon_size: Option<f32>,
    radius: Option<f32>,
    disabled: bool,
    disabled_opacity: f32,
    copied: bool,
    rest_ink: Option<Color>,
    fixed_ink: Option<Color>,
    focusable_when_disabled: bool,
    mirror_in_rtl: bool,
    activate_on_space: bool,
    custom_focus_ring: Option<&'static str>,
    no_focus_ring: bool,
    key: Option<String>,
    press: Option<TxAction<S>>,
}

impl<S: 'static> IconButton<S> {
    pub fn action(glyph: &'static Icon, label: impl Into<String>) -> Self {
        Self::new(glyph, label, ButtonIntent::Action)
    }

    pub fn toggle(glyph: &'static Icon, label: impl Into<String>, on: bool) -> Self {
        Self::new(glyph, label, ButtonIntent::Toggle(ToggleKind::Value(on)))
    }

    pub fn disclosure(glyph: &'static Icon, label: impl Into<String>, open: bool) -> Self {
        Self::new(
            glyph,
            label,
            ButtonIntent::Toggle(ToggleKind::Disclosure(open)),
        )
    }

    pub fn danger(glyph: &'static Icon, label: impl Into<String>) -> Self {
        Self::with_template(glyph, label, IconButtonTemplate::Danger)
    }

    pub fn new(glyph: &'static Icon, label: impl Into<String>, intent: ButtonIntent) -> Self {
        let mut button = Self::with_template(glyph, label, intent.template());
        button.intent = intent;
        button
    }

    pub(crate) fn with_template(
        glyph: &'static Icon,
        label: impl Into<String>,
        template: IconButtonTemplate,
    ) -> Self {
        Self {
            glyph,
            custom_glyph: None,
            label: label.into(),
            help: None,
            use_label_as_help: true,
            description: None,
            intent: ButtonIntent::Action,
            template,
            surface: IconButtonSurface::Ghost,
            flush_plate: false,
            profile: None,
            control_size: Some(ControlSize::Small),
            dimensions: None,
            icon_size: None,
            radius: None,
            disabled: false,
            disabled_opacity: 0.5,
            copied: false,
            rest_ink: None,
            fixed_ink: None,
            focusable_when_disabled: false,
            mirror_in_rtl: false,
            activate_on_space: true,
            custom_focus_ring: None,
            no_focus_ring: false,
            key: None,
            press: None,
        }
    }

    /// Applies a shared sizing, surface, and interaction profile. Explicit setters called after
    /// `profile(...)` override the profile defaults.
    pub fn profile(mut self, profile: IconButtonProfile) -> Self {
        self.profile = Some(profile);
        self.dimensions = None;
        self.custom_focus_ring = None;
        match profile {
            IconButtonProfile::RowInline => {
                self.control_size = None;
                self.surface = IconButtonSurface::Ghost;
                self.disabled_opacity = 0.3;
                self.custom_focus_ring = Some("accent-primary");
                self.activate_on_space = false;
            }
            IconButtonProfile::Compact => {
                self.control_size = None;
                self.surface = IconButtonSurface::Ghost;
                self.disabled_opacity = 0.5;
                self.activate_on_space = true;
            }
            IconButtonProfile::CompactBordered => {
                self.control_size = None;
                self.surface = IconButtonSurface::Ghost;
                self.disabled_opacity = 0.5;
                self.activate_on_space = true;
            }
            IconButtonProfile::Toolbar => {
                self.control_size = Some(ControlSize::Small);
                self.surface = IconButtonSurface::Ghost;
                self.disabled_opacity = 0.5;
                self.activate_on_space = true;
            }
            IconButtonProfile::CanvasToolbar => {
                self.control_size = None;
                self.surface = IconButtonSurface::Ghost;
                self.disabled_opacity = 0.55;
                self.activate_on_space = false;
            }
            IconButtonProfile::ControlToolbar => {
                self.control_size = None;
                self.surface = IconButtonSurface::Ghost;
                self.disabled_opacity = 0.55;
                self.activate_on_space = false;
            }
            IconButtonProfile::Header { touch } => {
                self.control_size = Some(if touch {
                    ControlSize::Large
                } else {
                    ControlSize::Regular
                });
                self.surface = IconButtonSurface::Ghost;
                self.disabled_opacity = 0.5;
                self.activate_on_space = true;
            }
            IconButtonProfile::Window => {
                self.control_size = None;
                self.surface = IconButtonSurface::Ghost;
                self.disabled_opacity = 0.5;
                self.activate_on_space = false;
            }
        }
        self
    }

    pub fn control_size(mut self, size: ControlSize) -> Self {
        self.control_size = Some(size);
        self.dimensions = None;
        self
    }

    /// Selects `ControlSize::Large` for touch layouts and `ControlSize::Regular` for desktop.
    pub fn touch_size(self, touch: bool) -> Self {
        self.control_size(if touch {
            ControlSize::Large
        } else {
            ControlSize::Regular
        })
    }

    pub(crate) fn size(mut self, side: f32) -> Self {
        self.dimensions = Some((side, side));
        self.control_size = None;
        self
    }

    pub(crate) fn dimensions(mut self, width: f32, height: f32) -> Self {
        self.dimensions = Some((width, height));
        self.control_size = None;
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

    pub(crate) fn radius(mut self, radius: f32) -> Self {
        self.radius = Some(radius);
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

    /// Marks a related surface visually (for example an already-open window).
    pub(crate) fn accent_treatment(mut self, active: bool) -> Self {
        self.template = IconButtonTemplate::Accent(active);
        self
    }

    pub(crate) fn neutral_treatment(mut self) -> Self {
        self.template = IconButtonTemplate::Action;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub(crate) fn disabled_opacity(mut self, opacity: f32) -> Self {
        self.disabled_opacity = opacity;
        self
    }

    /// Shows transient copied confirmation feedback (`CHECK` glyph in `status-success`) on copy buttons.
    pub fn copied(mut self, copied: bool) -> Self {
        self.copied = copied;
        self
    }

    pub(crate) fn rest_ink(mut self, color: Color) -> Self {
        self.rest_ink = Some(color);
        self
    }

    pub(crate) fn fixed_ink(mut self, color: Color) -> Self {
        self.fixed_ink = Some(color);
        self
    }

    pub fn focusable_when_disabled(mut self, yes: bool) -> Self {
        self.focusable_when_disabled = yes;
        self
    }

    pub fn mirror_in_rtl(mut self, yes: bool) -> Self {
        self.mirror_in_rtl = yes;
        self
    }

    pub fn activate_on_space(mut self, yes: bool) -> Self {
        self.activate_on_space = yes;
        self
    }

    pub(crate) fn focus_ring_role(mut self, role: &'static str) -> Self {
        self.custom_focus_ring = Some(role);
        self
    }

    pub(crate) fn no_focus_ring(mut self) -> Self {
        self.no_focus_ring = true;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Uses a pre-built icon element (for example an animated disclosure chevron) while still
    /// applying the shared template ink and hover/press coloring.
    pub fn custom_glyph(mut self, glyph: El) -> Self {
        self.custom_glyph = Some(glyph);
        self
    }

    pub fn on_press_tx(mut self, press: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.press = Some(Rc::new(press));
        self
    }

    pub fn on_press_rc(mut self, press: TxAction<S>) -> Self {
        self.press = Some(press);
        self
    }

    /// Keeps the background fill flush with the full outer hit box instead of the inset rounded
    /// plate (reserved for dedicated composer footer controls).
    pub(crate) fn flush_plate(mut self) -> Self {
        self.flush_plate = true;
        self
    }

    /// Builds the button using the active dark/light mode from [`layout::dark`].
    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    /// Builds the button for an explicit dark/light mode.
    pub fn build_for(self, dark: bool) -> El {
        self.build_inner(dark, false)
    }

    /// Opaque footer actions keep their ink and use an inset focus ring.
    pub(crate) fn build_filled(
        self,
        fill: Color,
        hover: Color,
        ink: Color,
        ring: (f32, Color),
    ) -> El {
        let disabled = self.disabled;
        let button = self
            .flush_plate()
            .fixed_ink(ink)
            .build()
            .fill(fill)
            .focus_ring(ring.0, -ring.0, ring.1)
            .motion(rune::Spring::NONE);
        if disabled {
            button
        } else {
            button.hover(hover).press(Color::TRANSPARENT)
        }
    }

    /// Validate the active message or file at press time, including on the web.
    pub(crate) fn build_copy(self, dark: bool, press: impl Fn(&mut S, &mut Tx) + 'static) -> El {
        self.on_press_tx(press).build_inner(dark, true)
    }

    fn build_inner(self, dark: bool, copy: bool) -> El {
        let t = tokens(dark);
        let k = kit(dark);
        let metrics = k
            .metrics
            .icon_button
            .expect("theme kit icon_button metrics");
        let (width, height, default_icon, default_radius) = match self.control_size {
            Some(size) => {
                let m = metrics.get(size);
                (m.size, m.size, m.icon, m.radius)
            }
            None => {
                let (w, h, icon, radius) = self
                    .profile
                    .unwrap_or(IconButtonProfile::Toolbar)
                    .metrics(dark);
                let (w, h) = self.dimensions.unwrap_or((w, h));
                (w, h, icon, radius)
            }
        };
        let icon_size = self.icon_size.unwrap_or(default_icon);
        let radius = self.radius.unwrap_or(default_radius);
        let active_toggle =
            matches!(self.template, IconButtonTemplate::Accent(true)) && !self.disabled;
        let inset_plate = !self.flush_plate && !self.disabled;

        let size = self.control_size.unwrap_or(ControlSize::Small);
        let native_glyph = !inset_plate
            && self.custom_glyph.is_none()
            && self.fixed_ink.is_none()
            && self.rest_ink.is_none()
            && self.template == IconButtonTemplate::Action
            && metrics.get(size).icon == icon_size;
        let (idle, lit) = match self.template {
            _ if copy && self.copied => {
                let ok = t.color("status-success");
                (ok, ok)
            }
            _ if active_toggle => (k.c.icon_contrast, k.c.icon_contrast),
            IconButtonTemplate::Danger => (k.c.icon_muted, crate::tokens::danger_icon_colors()[2]),
            IconButtonTemplate::Accent(_) => (k.c.icon_muted, k.c.icon_accent),
            IconButtonTemplate::Action => (k.c.icon_muted, k.c.icon_base),
        };
        let lit = self.fixed_ink.unwrap_or(lit);
        let mirror = self.mirror_in_rtl && self.custom_glyph.is_none();
        let rest_glyph = if self.copied {
            &crate::icons::CHECK
        } else {
            self.glyph
        };
        let glyph = || {
            let rest = self.rest_ink.filter(|_| {
                !active_toggle && !self.disabled && self.template != IconButtonTemplate::Danger
            });
            let glyph = self
                .custom_glyph
                .unwrap_or_else(|| icon(rest_glyph, icon_size).key("icon"))
                .color(self.fixed_ink.or(rest).unwrap_or(idle))
                .a11y_hidden();
            if self.disabled {
                glyph
            } else {
                glyph.group_color(lit)
            }
        };

        let click = (!self.disabled)
            .then(|| {
                self.press.as_ref().map(|action| {
                    let action = action.clone();
                    rune::TxHandler::new(move |s: &mut S, tx| action(s, tx))
                })
            })
            .flatten();
        let native_toggle = !self.disabled
            && self.template == self.intent.template()
            && matches!(
                self.intent,
                ButtonIntent::Toggle(ToggleKind::Value(_) | ToggleKind::Disclosure(_))
            );
        let idle_surface = self.surface.idle_fill(&t);
        let (fill, hover, pressed) = if active_toggle {
            let (fill, hover) = t.icon_toggle_active_fills();
            (fill, hover, hover)
        } else if self.template == IconButtonTemplate::Danger {
            let [hover, press, _] = crate::tokens::danger_icon_colors();
            (idle_surface, hover, press)
        } else {
            (idle_surface, k.c.hover, k.c.pressed)
        };
        let mut btn = if copy && native_glyph && !self.disabled {
            CopyButton::deferred()
                .on_copy_handler(click.expect("build_copy supplies a callback"))
                .label(&self.label)
                .copied_label(&self.label)
                .icon(self.glyph)
                .copied_icon(&crate::icons::CHECK)
                .copied_color(t.color("status-success"))
                .copied(self.copied)
                .control_size(size)
                .build(&k)
                .fill(fill)
                .size(width, height)
                .press_on_return()
        } else {
            let mut button = if native_glyph {
                KitIconButton::new(rest_glyph)
            } else if inset_plate {
                let plate_w = (width - ICON_PLATE_INSET).max(icon_size + 4.0).min(width);
                let plate_h = (height - ICON_PLATE_INSET).max(icon_size + 4.0).min(height);
                let plate_radius = self.radius.unwrap_or(ICON_PLATE_RADIUS);
                let plate_fill = if active_toggle {
                    fill
                } else {
                    Color::TRANSPARENT
                };
                KitIconButton::from_el(
                    row()
                        .size(plate_w, plate_h)
                        .center()
                        .radius(plate_radius)
                        .fill(plate_fill)
                        .group_fill(hover)
                        .child(glyph()),
                )
            } else {
                KitIconButton::from_el(glyph())
            }
            .variant(IconButtonVariant::GhostMuted)
            .label(self.label.clone())
            .control_size(size)
            .size_px(width, height)
            .mirror_in_rtl(mirror)
            .disabled(self.disabled && !self.focusable_when_disabled)
            .aria_disabled(self.disabled && self.focusable_when_disabled)
            .press_on_return(true);
            let custom_surface = inset_plate
                || active_toggle
                || self.template == IconButtonTemplate::Danger
                || self.surface != IconButtonSurface::Ghost;
            if custom_surface || self.disabled {
                let disabled = self.disabled;
                let disabled_opacity = self.disabled_opacity;
                let (outer_fill, outer_hover, outer_pressed) = if inset_plate {
                    (idle_surface, idle_surface, idle_surface)
                } else {
                    (fill, hover, pressed)
                };
                button = button.skin_with(move |mut skin| {
                    if custom_surface {
                        skin = skin
                            .fill(outer_fill)
                            .hover(outer_hover)
                            .pressed(outer_pressed);
                    }
                    if disabled {
                        skin = skin.disabled_opacity(disabled_opacity);
                    }
                    skin
                });
            }
            // Only the visual toggle follows Kit's active fill. Favorites and
            // neutral disclosures expose state without tinting their surface.
            if native_toggle {
                button = match self.intent {
                    ButtonIntent::Toggle(ToggleKind::Value(on)) => button.pressed(on),
                    ButtonIntent::Toggle(ToggleKind::Disclosure(open)) => button.expanded(open),
                    _ => button,
                };
            }
            if let Some(click) = click {
                button = button.on_press(click);
            }
            button.build(&k)
        };
        if !native_toggle {
            btn = self.intent.apply(btn);
        }
        btn = btn.radius(radius);

        if let Some(key) = self.key {
            btn = btn.key(key);
        }
        if self.use_label_as_help {
            btn = btn.help(self.label);
        } else if let Some(help) = self.help {
            // Kit supplies an empty description which suppresses Rune's help fallback.
            if self.description.is_none() && !help.trim().starts_with(self.label.trim()) {
                btn = btn.description(&help);
            }
            btn = btn.help(help);
        }
        if let Some(desc) = self.description {
            btn = btn.description(desc);
        }
        if self.no_focus_ring {
            btn = btn.no_focus_ring();
        } else {
            let ring_role = self.custom_focus_ring.unwrap_or("focus-ring-color");
            btn = btn.focus_ring(
                t.metric("windowIconFocus", "outlineWidth").px(),
                t.metric("windowIconFocus", "outlineOffset").px(),
                t.color(ring_role),
            );
        }

        if !self.disabled {
            btn = btn.hover_group_pointer().press_color(lit);
            // Handle activation before ancestor shortcuts and dialog defaults.
            if let Some(action) = self.press {
                btn = if self.activate_on_space {
                    btn.on_key(enter_or_space_action(action))
                } else {
                    btn.on_key(enter_action(action))
                };
            }
        }
        btn
    }
}

/// Toolbar-sized copy icon button backed by `rune_kit::CopyButton::deferred()`.
pub fn copy_button<S: 'static>(
    label: impl Into<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    copy_button_with_state(label, false, disabled, press)
}

/// Toolbar-sized copy icon button backed by `rune_kit::CopyButton::deferred()`,
/// exposing transient copied confirmation (`CHECK` glyph) when `copied` is true.
pub fn copy_button_with_state<S: 'static>(
    label: impl Into<String>,
    copied: bool,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    IconButton::action(&crate::icons::COPY, label)
        .profile(IconButtonProfile::Toolbar)
        .copied(copied)
        .disabled(disabled)
        .build_copy(layout::dark(), press)
}

#[cfg(test)]
#[path = "icon_button_tests.rs"]
mod tests;
