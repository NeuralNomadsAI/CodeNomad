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
use rune_kit::ControlSize;
use std::rc::Rc;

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
    /// Semantic surface token with a 1px (or token-width) `"border-base"` border.
    Bordered {
        fill_role: &'static str,
        border_width: f32,
    },
}

impl IconButtonSurface {
    fn idle_fill(self, t: &crate::Tokens) -> Color {
        match self {
            Self::Ghost => Color::TRANSPARENT,
            Self::Fill(role)
            | Self::Bordered {
                fill_role: role, ..
            } => t.color(role),
        }
    }

    fn border_width(self) -> Option<f32> {
        match self {
            Self::Bordered { border_width, .. } if border_width > 0.0 => Some(border_width),
            _ => None,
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
    control_size: Option<ControlSize>,
    dimensions: Option<(f32, f32)>,
    icon_size: Option<f32>,
    radius: Option<f32>,
    disabled: bool,
    disabled_opacity: f32,
    force_hovered: bool,
    rest_ink: Option<Color>,
    fixed_ink: Option<Color>,
    caption: Option<El>,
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
            control_size: Some(ControlSize::Small),
            dimensions: None,
            icon_size: None,
            radius: None,
            disabled: false,
            disabled_opacity: 0.5,
            force_hovered: false,
            rest_ink: None,
            fixed_ink: None,
            caption: None,
            focusable_when_disabled: false,
            mirror_in_rtl: false,
            activate_on_space: true,
            custom_focus_ring: None,
            no_focus_ring: false,
            key: None,
            press: None,
        }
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

    pub fn size(mut self, side: f32) -> Self {
        self.dimensions = Some((side, side));
        self.control_size = None;
        self
    }

    pub fn dimensions(mut self, width: f32, height: f32) -> Self {
        self.dimensions = Some((width, height));
        self.control_size = None;
        self
    }

    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = Some(size);
        self
    }

    pub fn surface(mut self, surface: IconButtonSurface) -> Self {
        self.surface = surface;
        self
    }

    pub fn radius(mut self, radius: f32) -> Self {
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

    pub(crate) fn caption(mut self, caption: El) -> Self {
        self.caption = Some(caption);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    pub fn disabled_opacity(mut self, opacity: f32) -> Self {
        self.disabled_opacity = opacity;
        self
    }

    pub(crate) fn force_hovered(mut self, hovered: bool) -> Self {
        self.force_hovered = hovered;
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

    pub fn focus_ring_role(mut self, role: &'static str) -> Self {
        self.custom_focus_ring = Some(role);
        self
    }

    pub fn no_focus_ring(mut self) -> Self {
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

    /// Builds the button using the active dark/light mode from [`layout::dark`].
    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    /// Builds the button for an explicit dark/light mode.
    pub fn build_for(self, dark: bool) -> El {
        let t = tokens(dark);
        let k = kit(dark);
        let (width, height, default_icon, default_radius) = match self.control_size {
            Some(size) => {
                let metrics = k
                    .metrics
                    .icon_button
                    .as_ref()
                    .expect("theme kit icon_button metrics");
                let m = match size {
                    ControlSize::Mini => metrics.mini,
                    ControlSize::Small => metrics.small,
                    ControlSize::Regular => metrics.regular,
                    ControlSize::Large => metrics.large,
                    ControlSize::ExtraLarge => metrics.extra_large,
                    _ => metrics.regular,
                };
                (m.size, m.size, m.icon, m.radius)
            }
            None => {
                let (w, h) = self.dimensions.unwrap_or_else(|| {
                    let s = t.length(Length::IconButton).px();
                    (s, s)
                });
                (w, h, t.length(Length::Icon).px(), 0.0)
            }
        };
        let icon_size = self.icon_size.unwrap_or(default_icon);
        let radius = self.radius.unwrap_or(default_radius);
        let active_toggle =
            matches!(self.template, IconButtonTemplate::Accent(true)) && !self.disabled;

        let (rest_fill, hover_fill, press_fill, rest_ink, lit_ink) = if active_toggle {
            let (active_bg, active_hover) = t.icon_toggle_active_fills();
            (
                active_bg,
                active_hover,
                active_hover,
                k.c.icon_base,
                k.c.icon_base,
            )
        } else {
            let rest_fill = self.surface.idle_fill(&t);
            match self.template {
                IconButtonTemplate::Action => (
                    rest_fill,
                    k.c.hover,
                    k.c.pressed,
                    k.c.icon_muted,
                    k.c.icon_base,
                ),
                IconButtonTemplate::Accent(_) => (
                    rest_fill,
                    k.c.hover,
                    k.c.pressed,
                    k.c.icon_muted,
                    k.c.icon_accent,
                ),
                IconButtonTemplate::Danger => {
                    let [hover, press, ink] = crate::tokens::danger_icon_colors();
                    (rest_fill, hover, press, k.c.icon_muted, ink)
                }
            }
        };

        let rest_ink = self
            .fixed_ink
            .or(self.rest_ink.filter(|_| {
                !active_toggle && !self.disabled && self.template != IconButtonTemplate::Danger
            }))
            .unwrap_or(rest_ink);
        let lit_ink = self.fixed_ink.unwrap_or(lit_ink);
        let (rest_fill, rest_ink) = if self.force_hovered && !self.disabled {
            (hover_fill, lit_ink)
        } else {
            (rest_fill, rest_ink)
        };

        let mut glyph_el = match self.custom_glyph {
            Some(custom) => custom.color(rest_ink),
            None => {
                let mut el = icon(self.glyph, icon_size)
                    .key("icon")
                    .color(rest_ink)
                    .a11y_hidden();
                if self.mirror_in_rtl {
                    el = el.mirror_in_rtl();
                }
                el
            }
        };
        if !self.disabled {
            glyph_el = glyph_el.group_color(lit_ink);
        }

        let mut btn = self
            .intent
            .apply(row())
            .center()
            .radius(radius)
            .label(self.label.clone())
            .disabled(self.disabled)
            .focusable(!self.disabled || self.focusable_when_disabled)
            .fill(rest_fill);
        btn = if self.caption.is_some() {
            btn.h(height)
                .min_w(width)
                .px(t.space(Space::Sm).px())
                .gap(t.space(Space::Xs).px())
        } else {
            btn.size(width, height)
        };

        if let Some(key) = self.key {
            btn = btn.key(key);
        }
        let help = if self.use_label_as_help {
            Some(self.label)
        } else {
            self.help
        };
        if let Some(help) = help {
            btn = btn.help(help);
        }
        if let Some(desc) = self.description {
            btn = btn.description(desc);
        }
        if let Some(border_width) = self.surface.border_width() {
            btn = btn
                .border(border_width, t.color("border-base"))
                .border_layout();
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

        btn = btn.child(glyph_el).children(self.caption);

        if self.disabled {
            btn.opacity(self.disabled_opacity)
        } else {
            btn = k
                .interactive_with(btn, hover_fill, press_fill)
                .hover_group_pointer()
                .press_color(lit_ink);
            if let Some(action) = self.press {
                let click = action.clone();
                btn = btn.on_press_tx(move |s, tx| click(s, tx));
                btn = if self.activate_on_space {
                    btn.on_key(enter_or_space_action(action))
                } else {
                    btn.on_key(enter_action(action))
                };
            }
            btn
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::icons::PLUS;
    use rune::{Cx, Env, Runtime, col};

    #[test]
    fn intents_expose_only_their_own_accessible_state() {
        fn find<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a serde_json::Value> {
            if node["key"] == key {
                return Some(node);
            }
            node["children"]
                .as_array()?
                .iter()
                .find_map(|child| find(child, key))
        }

        const CASES: [(&str, ButtonIntent, Option<&str>); 7] = [
            ("command", ButtonIntent::Action, None),
            (
                "value",
                ButtonIntent::Toggle(ToggleKind::Value(true)),
                Some("checked"),
            ),
            (
                "favorite",
                ButtonIntent::Toggle(ToggleKind::Favorite(false)),
                Some("unchecked"),
            ),
            (
                "collapsed",
                ButtonIntent::Toggle(ToggleKind::Disclosure(false)),
                Some("collapsed"),
            ),
            (
                "expanded",
                ButtonIntent::Toggle(ToggleKind::Disclosure(true)),
                Some("expanded"),
            ),
            (
                "selected",
                ButtonIntent::Selection(SelectionRole::Option, true),
                Some("selected"),
            ),
            (
                "unselected",
                ButtonIntent::Selection(SelectionRole::Option, false),
                Some("unselected"),
            ),
        ];
        let mut rt = Runtime::new(
            (),
            |_, _| {
                col().children(CASES.iter().map(|&(key, intent, _)| {
                    let mut button = IconButton::new(&PLUS, key, intent)
                        .key(key)
                        .on_press_tx(|_: &mut (), _| {});
                    if intent == ButtonIntent::Action {
                        button = button.accent_treatment(true);
                    }
                    button.build_for(true)
                }))
            },
            (240.0, 360.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let tree = rt.accessibility_json();
        for (key, _, expected) in CASES {
            let node = find(&tree, key).unwrap_or_else(|| panic!("missing {key}: {tree}"));
            let states: Vec<_> = node["states"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|state| state.as_str())
                .filter(|state| {
                    matches!(
                        *state,
                        "checked"
                            | "unchecked"
                            | "collapsed"
                            | "expanded"
                            | "selected"
                            | "unselected"
                    )
                })
                .collect();
            assert_eq!(
                states,
                expected.into_iter().collect::<Vec<_>>(),
                "{key}: {node}"
            );
        }
    }

    fn icon_color(rt: &Runtime<()>, button_key: &str) -> Color {
        let elements = rt.elements();
        let parent = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(button_key))
            .unwrap_or_else(|| panic!("button {button_key} not found"));
        let prefix = format!("{}/", parent.path);
        elements
            .iter()
            .find(|el| el.key.as_deref() == Some("icon") && el.path.starts_with(&prefix))
            .and_then(|el| el.text_color)
            .unwrap_or_else(|| panic!("icon under {button_key} not found"))
    }

    fn center(rt: &Runtime<()>, key: &str) -> (f32, f32) {
        let elements = rt.elements();
        let [x, y, w, h] = elements
            .iter()
            .find(|el| el.key.as_deref() == Some(key))
            .unwrap()
            .visible;
        (x + w * 0.5, y + h * 0.5)
    }

    fn assert_color_eq(actual: Color, expected: Color, context: &str) {
        assert!(
            (actual.r - expected.r).abs() < 1e-4
                && (actual.g - expected.g).abs() < 1e-4
                && (actual.b - expected.b).abs() < 1e-4
                && (actual.a - expected.a).abs() < 1e-4,
            "{context}: expected {expected:?}, got {actual:?}"
        );
    }

    #[test]
    fn action_toggle_and_danger_templates_follow_rollover_and_press_contract() {
        fn view(_: &(), _: &mut Cx<()>) -> El {
            col()
                .padding(8.0)
                .gap(8.0)
                .child(
                    IconButton::action(&PLUS, "Action")
                        .key("btn-action")
                        .on_press_tx(|_: &mut (), _| {})
                        .build_for(true),
                )
                .child(
                    IconButton::toggle(&PLUS, "Toggle off", false)
                        .key("btn-toggle-off")
                        .on_press_tx(|_: &mut (), _| {})
                        .build_for(true),
                )
                .child(
                    IconButton::toggle(&PLUS, "Toggle on", true)
                        .key("btn-toggle-on")
                        .on_press_tx(|_: &mut (), _| {})
                        .build_for(true),
                )
                .child(
                    IconButton::danger(&PLUS, "Delete")
                        .key("btn-danger")
                        .on_press_tx(|_: &mut (), _| {})
                        .build_for(true),
                )
                .child(
                    row()
                        .key("hover-row")
                        .w(160.0)
                        .h(32.0)
                        .hover_group()
                        .child(rune::el().w(80.0).h(32.0))
                        .child(
                            IconButton::action(&PLUS, "Row action")
                                .key("btn-in-row")
                                .on_press_tx(|_: &mut (), _| {})
                                .build_for(true),
                        ),
                )
        }

        let k = kit(true);
        let mut rt = Runtime::new((), view, (240.0, 260.0), Env::new(true, 1.0));
        rt.frame(0.0);

        // Rest colors
        assert_color_eq(icon_color(&rt, "btn-action"), k.c.icon_muted, "action rest");
        assert_color_eq(
            icon_color(&rt, "btn-toggle-off"),
            k.c.icon_muted,
            "toggle off rest",
        );
        assert_color_eq(
            icon_color(&rt, "btn-toggle-on"),
            k.c.icon_base,
            "toggle on rest",
        );
        assert_color_eq(icon_color(&rt, "btn-danger"), k.c.icon_muted, "danger rest");

        // Action hover + press -> icon_base
        let (ax, ay) = center(&rt, "btn-action");
        rt.pointer_move(ax, ay);
        rt.frame(0.3);
        assert_color_eq(icon_color(&rt, "btn-action"), k.c.icon_base, "action hover");
        rt.pointer_down(ax, ay);
        rt.frame(0.3);
        assert_color_eq(icon_color(&rt, "btn-action"), k.c.icon_base, "action press");
        rt.pointer_up(ax, ay);
        rt.frame(0.3);

        // Toggle off hover + press -> icon_accent
        let (tx, ty) = center(&rt, "btn-toggle-off");
        rt.pointer_move(tx, ty);
        rt.frame(0.3);
        assert_color_eq(
            icon_color(&rt, "btn-toggle-off"),
            k.c.icon_accent,
            "toggle off hover",
        );
        rt.pointer_down(tx, ty);
        rt.frame(0.3);
        assert_color_eq(
            icon_color(&rt, "btn-toggle-off"),
            k.c.icon_accent,
            "toggle off press",
        );
        rt.pointer_up(tx, ty);
        rt.frame(0.3);

        let (dx, dy) = center(&rt, "btn-danger");
        let [_, _, danger_ink] = crate::tokens::danger_icon_colors();
        rt.pointer_move(dx, dy);
        rt.frame(0.3);
        assert_color_eq(icon_color(&rt, "btn-danger"), danger_ink, "danger hover");
        // The hover/press overlay draws over an unchanged transparent fill.
        let danger = |rt: &Runtime<()>| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("btn-danger"))
                .unwrap()
        };
        let hovered = danger(&rt);
        assert!(hovered.hover > 0.0, "danger hover overlay applies");
        assert_color_eq(hovered.fill, Color::TRANSPARENT, "danger hover fill");
        rt.pointer_down(dx, dy);
        rt.frame(0.3);
        assert_color_eq(icon_color(&rt, "btn-danger"), danger_ink, "danger press");
        let pressed = danger(&rt);
        assert!(pressed.press > 0.0, "danger press overlay applies");
        assert_color_eq(pressed.fill, Color::TRANSPARENT, "danger press fill");
        rt.pointer_up(dx, dy);
        rt.frame(0.3);

        // Enclosing hover_group row must NOT light button icon when hovering row outside button
        let [rx, ry, _, rh] = rt
            .elements()
            .iter()
            .find(|el| el.key.as_deref() == Some("hover-row"))
            .unwrap()
            .visible;
        rt.pointer_move(rx + 10.0, ry + rh * 0.5);
        rt.frame(0.3);
        assert_color_eq(
            icon_color(&rt, "btn-in-row"),
            k.c.icon_muted,
            "row hover outside the button keeps the icon muted",
        );
        let (bx, by) = center(&rt, "btn-in-row");
        rt.pointer_move(bx, by);
        rt.frame(0.3);
        assert_color_eq(
            icon_color(&rt, "btn-in-row"),
            k.c.icon_base,
            "hovering the button itself inside a hover_group row lights its icon",
        );
    }
}
