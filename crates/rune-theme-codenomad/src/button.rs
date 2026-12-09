//! Single themed text-button matrix and modal footer layout for CodeNomad Rune.
//!
//! Variants map onto `rune_kit::Button` (`Primary` -> `Submit`, `Secondary` -> `Neutral`,
//! `Ghost` -> `Ghost` / `GhostMuted`, `Danger` -> `Danger`) plus the inline `Link` role.
//! Height tiers follow `ControlSize` from `kit.rs` with square corners (`button-radius: 0`),
//! shared focus rings, Enter + Space activation, and inert disabled states.
use crate::{
    Space, TextRole, kit,
    layout::{self, Layout, enter_action},
    primitives::{TxAction, enter_or_space_action, enter_space_or_escape_action},
    tokens,
};
use rune::{Color, El, Icon, Key, KeyEvent, Mods, TextStyle, Tx, icon, row, text};
pub use rune_kit::ControlSize;
use rune_kit::{Button as KitButton, ButtonSkin, ButtonVariant as KitVariant, Kit};
use std::rc::Rc;

/// Semantic text-button emphasis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonVariant {
    /// High-emphasis affirmative command (`button-primary-bg`, `button-primary-text`).
    Primary,
    /// Default bordered control (`surface-control`, 1px `border-base`, `text-primary`).
    Secondary,
    /// Borderless transparent command (`text-primary`, or `text-secondary` when muted).
    Ghost,
    /// Destructive text command (`surface-control`, 1px `border-base`, `status-error-fg`).
    Danger,
    /// Inline accent text action or navigation link (`accent-primary`, transparent at rest).
    Link,
}

/// Optional resting surface override for `Secondary` controls resting flush on a canvas or bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ButtonSurface {
    #[default]
    Default,
    /// Canvas-matched fill with 1px `border-base` (toolbar and inline commit triggers).
    Canvas,
    /// Transparent fill with 1px `border-base` (compact status-bar tertiary actions).
    Outline,
}

type LabelBuilder = Box<dyn FnOnce(TextStyle, Color) -> El>;

/// Shared builder for text buttons and inline link-like buttons across CodeNomad Rune.
pub struct Button<S: 'static> {
    label: String,
    variant: ButtonVariant,
    control_size: ControlSize,
    muted: bool,
    surface: ButtonSurface,
    icon: Option<&'static Icon>,
    icon_size: Option<f32>,
    mirror_icon_in_rtl: bool,
    leading: Option<El>,
    trailing: Option<El>,
    label_with: Option<LabelBuilder>,
    accessible_label: Option<String>,
    description: Option<String>,
    help: Option<String>,
    disabled: bool,
    focusable_when_disabled: bool,
    expanded: Option<bool>,
    pressed: Option<bool>,
    navigation_link: bool,
    key: Option<String>,
    autofocus: bool,
    press: Option<TxAction<S>>,
    on_escape: Option<TxAction<S>>,
    kit_override: Option<Kit>,
}

impl<S: 'static> Button<S> {
    pub fn new(label: impl Into<String>, variant: ButtonVariant) -> Self {
        Self {
            label: label.into(),
            variant,
            control_size: ControlSize::Regular,
            muted: false,
            surface: ButtonSurface::Default,
            icon: None,
            icon_size: None,
            mirror_icon_in_rtl: false,
            leading: None,
            trailing: None,
            label_with: None,
            accessible_label: None,
            description: None,
            help: None,
            disabled: false,
            focusable_when_disabled: false,
            expanded: None,
            pressed: None,
            navigation_link: false,
            key: None,
            autofocus: false,
            press: None,
            on_escape: None,
            kit_override: None,
        }
    }

    pub fn primary(label: impl Into<String>) -> Self {
        Self::new(label, ButtonVariant::Primary)
    }

    pub fn secondary(label: impl Into<String>) -> Self {
        Self::new(label, ButtonVariant::Secondary)
    }

    pub fn ghost(label: impl Into<String>) -> Self {
        Self::new(label, ButtonVariant::Ghost)
    }

    pub fn danger(label: impl Into<String>) -> Self {
        Self::new(label, ButtonVariant::Danger)
    }

    pub fn link(label: impl Into<String>) -> Self {
        Self::new(label, ButtonVariant::Link)
    }

    pub fn control_size(mut self, size: ControlSize) -> Self {
        self.control_size = size;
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

    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    pub fn surface(mut self, surface: ButtonSurface) -> Self {
        self.surface = surface;
        self
    }

    pub fn icon(mut self, glyph: &'static Icon) -> Self {
        self.icon = Some(glyph);
        self
    }

    pub fn icon_size(mut self, size: f32) -> Self {
        self.icon_size = Some(size);
        self
    }

    pub fn mirror_icon_in_rtl(mut self, yes: bool) -> Self {
        self.mirror_icon_in_rtl = yes;
        self
    }

    pub fn leading(mut self, el: El) -> Self {
        self.leading = Some(el);
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing = Some(el);
        self
    }

    pub fn label_with(mut self, f: impl FnOnce(TextStyle, Color) -> El + 'static) -> Self {
        self.label_with = Some(Box::new(f));
        self
    }

    pub fn accessible_label(mut self, label: impl Into<String>) -> Self {
        self.accessible_label = Some(label.into());
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn help(mut self, help: impl Into<String>) -> Self {
        self.help = Some(help.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Preserves disabled appearance and `aria-disabled` while keeping keyboard focusability.
    pub fn focusable_when_disabled(mut self, yes: bool) -> Self {
        self.focusable_when_disabled = yes;
        self
    }

    pub fn expanded(mut self, open: bool) -> Self {
        self.expanded = Some(open);
        self
    }

    pub fn pressed(mut self, on: bool) -> Self {
        self.pressed = Some(on);
        self
    }

    /// Marks the control as a navigation link (`role="link"`, activated by click and Enter).
    pub fn navigation_link(mut self, yes: bool) -> Self {
        self.navigation_link = yes;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn autofocus(mut self, yes: bool) -> Self {
        self.autofocus = yes;
        self
    }

    pub fn on_press(mut self, press: impl Fn(&mut S) + 'static) -> Self {
        self.press = Some(Rc::new(move |s, _| press(s)));
        self
    }

    pub fn on_press_tx(mut self, press: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.press = Some(Rc::new(press));
        self
    }

    pub(crate) fn on_press_rc(mut self, press: TxAction<S>) -> Self {
        self.press = Some(press);
        self
    }

    pub(crate) fn on_escape_opt(mut self, close: Option<TxAction<S>>) -> Self {
        self.on_escape = close;
        self
    }

    pub(crate) fn kit_override(mut self, kit: Kit) -> Self {
        self.kit_override = Some(kit);
        self
    }

    /// Builds the button using the active dark/light mode from [`layout::dark`].
    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    /// Builds the button for an explicit dark/light mode.
    pub fn build_for(self, dark: bool) -> El {
        if self.variant == ButtonVariant::Link {
            return self.build_link(dark);
        }
        self.build_kit(dark)
    }

    fn build_link(self, dark: bool) -> El {
        let t = tokens(dark);
        let k = kit(dark);
        let ink = t.color(if self.disabled {
            "text-muted"
        } else {
            "accent-primary"
        });
        let (style, py, icon_side) = match self.control_size {
            ControlSize::Mini => (k.ty.small_medium, 2.0, 12.0),
            ControlSize::Small => (t.text(TextRole::Small), 0.0, 12.0),
            _ => (t.text(TextRole::Body), 4.0, 14.0),
        };
        let icon_side = self.icon_size.unwrap_or(icon_side);
        let a11y_label = self.accessible_label.unwrap_or_else(|| self.label.clone());
        let mut btn = row()
            .center_y()
            .gap(t.space(Space::Xs).px())
            .px(2.0)
            .py(py)
            .radius(0.0)
            .role(if self.navigation_link {
                "link"
            } else {
                "button"
            })
            .label(a11y_label);
        if let Some(leading) = self.leading {
            btn = btn.child(leading.a11y_hidden());
        }
        if let Some(glyph) = self.icon {
            let mut ic = icon(glyph, icon_side).color(ink).a11y_hidden();
            if self.mirror_icon_in_rtl {
                ic = ic.mirror_in_rtl();
            }
            btn = btn.child(ic);
        }
        let label_el = if let Some(custom_label) = self.label_with {
            custom_label(style, ink).a11y_hidden()
        } else {
            let mut el = text(self.label.as_str())
                .key("label")
                .font(style)
                .color(ink)
                .a11y_hidden();
            if self.control_size == ControlSize::Mini {
                el = el.wrap_anywhere().shrink().min_w(0.0);
            }
            el
        };
        btn = btn.child(label_el);
        if let Some(trailing) = self.trailing {
            btn = btn.child(trailing.a11y_hidden());
        }
        if let Some(help) = self.help {
            btn = btn.help(help);
        }
        if let Some(desc) = self.description {
            btn = btn.description(desc);
        }
        if let Some(open) = self.expanded {
            btn = btn.expanded(open);
        }
        if let Some(on) = self.pressed {
            btn = btn.checked(on);
        }
        if self.disabled && self.focusable_when_disabled {
            btn = btn.disabled(false).focusable(true).aria_disabled(true);
        } else {
            btn = btn.disabled(self.disabled).focusable(!self.disabled);
        }
        if self.disabled {
            if self.focusable_when_disabled
                && let Some(escape) = self.on_escape
            {
                btn = btn.on_key(escape_only_action(escape));
            }
        } else {
            btn = btn.hover(t.color("surface-hover-overlay"));
            if let Some(action) = self.press {
                let click = action.clone();
                btn = btn.on_press_tx(move |s, tx| click(s, tx));
                if self.navigation_link {
                    btn = btn.on_key(navigation_link_action(action, self.on_escape));
                } else if self.on_escape.is_some() {
                    btn = btn.on_key(enter_space_or_escape_action(action, self.on_escape));
                } else {
                    btn = btn.on_key(enter_or_space_action(action));
                }
            } else if let Some(escape) = self.on_escape {
                btn = btn.on_key(escape_only_action(escape));
            }
        }
        btn = btn.focus_ring(2.0, 2.0, k.c.border_focus);
        if let Some(key) = self.key {
            btn = btn.key(key);
        }
        if self.autofocus {
            btn = btn.autofocus();
        }
        btn
    }

    fn build_kit(self, dark: bool) -> El {
        let t = tokens(dark);
        let kit_variant = match self.variant {
            ButtonVariant::Primary => KitVariant::Submit,
            ButtonVariant::Secondary => KitVariant::Neutral,
            ButtonVariant::Ghost if self.muted => KitVariant::GhostMuted,
            ButtonVariant::Ghost => KitVariant::Ghost,
            ButtonVariant::Danger => KitVariant::Danger,
            ButtonVariant::Link => unreachable!(),
        };
        let needs_custom_kit = self.kit_override.is_some()
            || self.surface != ButtonSurface::Default
            || (self.variant == ButtonVariant::Secondary && self.muted);
        let base_kit = kit(dark);
        let owned_kit = needs_custom_kit.then(|| {
            let mut k = self.kit_override.unwrap_or_else(|| base_kit.clone());
            if self.variant == ButtonVariant::Secondary && self.muted {
                k.c.text_base = t.color("text-secondary");
            }
            match self.surface {
                ButtonSurface::Default => {}
                ButtonSurface::Canvas => {
                    k.c.bg_button_neutral = t.color("surface-canvas");
                    k.c.hover = t.color("surface-hover");
                    k.c.pressed = t.color("surface-hover");
                }
                ButtonSurface::Outline => {
                    k.c.bg_button_neutral = Color::TRANSPARENT;
                    k.c.hover = t.color("surface-hover");
                    k.c.pressed = t.color("surface-hover");
                }
            }
            k
        });
        let k: &Kit = match &owned_kit {
            Some(k) => k,
            None => &base_kit,
        };

        let mut kb = KitButton::new(self.label.as_str())
            .variant(kit_variant)
            .control_size(self.control_size);
        let mut leading = self.leading;
        if let Some(glyph) = self.icon {
            if !self.mirror_icon_in_rtl && self.icon_size.is_none() {
                kb = kb.icon(glyph);
            } else {
                let side = self
                    .icon_size
                    .unwrap_or_else(|| metric_icon_size(k, self.control_size));
                let ink = if kit_variant == KitVariant::GhostMuted
                    && !self.disabled
                    && (self.expanded == Some(true) || self.pressed == Some(true))
                {
                    k.c.icon_base
                } else {
                    ButtonSkin::for_variant(k, kit_variant).icon
                };
                let mut ic = icon(glyph, side).key("icon").color(ink).a11y_hidden();
                if self.mirror_icon_in_rtl {
                    ic = ic.mirror_in_rtl();
                }
                leading = Some(match leading {
                    Some(prev) => row()
                        .center_y()
                        .gap(t.space(Space::Xs).px())
                        .child(prev)
                        .child(ic),
                    None => ic,
                });
            }
        }
        if let Some(leading) = leading {
            kb = kb.leading(leading);
        }
        if let Some(trailing) = self.trailing {
            kb = kb.trailing(trailing);
        }
        if let Some(custom_label) = self.label_with {
            kb = kb.label_with(custom_label);
        }
        if let Some(open) = self.expanded {
            kb = kb.expanded(open);
        }
        if let Some(on) = self.pressed {
            kb = kb.pressed(on);
        }
        if let Some(help) = self.help {
            kb = kb.help(help);
        }

        let mut el = if self.disabled {
            let built = kb.disabled(true).build(k);
            if self.focusable_when_disabled {
                let mut focusable = built.disabled(false).focusable(true).aria_disabled(true);
                if let Some(escape) = self.on_escape {
                    focusable = focusable.on_key(escape_only_action(escape));
                }
                focusable
            } else {
                built
            }
        } else if let Some(action) = self.press {
            let click = action.clone();
            let built = kb.on_press_tx(move |s, tx| click(s, tx)).build(k);
            if self.navigation_link {
                built.on_key(navigation_link_action(action, self.on_escape))
            } else if let Some(escape) = self.on_escape {
                built.on_key(enter_or_escape_action(action, escape))
            } else {
                built.on_key(enter_action(action))
            }
        } else {
            let mut built = kb.build(k);
            if let Some(escape) = self.on_escape {
                built = built.on_key(escape_only_action(escape));
            }
            built
        };

        if self.navigation_link {
            el = el.role("link");
        }
        if let Some(a11y_label) = self.accessible_label {
            el = el.label(a11y_label);
        }
        if let Some(desc) = self.description {
            el = el.description(desc);
        }
        if let Some(key) = self.key {
            el = el.key(key);
        }
        if self.autofocus {
            el = el.autofocus();
        }
        el
    }
}

fn metric_icon_size(k: &Kit, size: ControlSize) -> f32 {
    let Some(metrics) = k.metrics.button.as_ref() else {
        return 16.0;
    };
    match size {
        ControlSize::Mini => metrics.mini.icon,
        ControlSize::Small => metrics.small.icon,
        ControlSize::Regular => metrics.regular.icon,
        ControlSize::Large => metrics.large.icon,
        ControlSize::ExtraLarge => metrics.extra_large.icon,
        _ => metrics.regular.icon,
    }
}

fn escape_only_action<S: 'static>(
    escape: TxAction<S>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s, event, tx| {
        if event.mods != Mods::default() || event.key != Key::Escape {
            return false;
        }
        if !tx.key_repeat() {
            escape(s, tx);
        }
        true
    }
}

fn enter_or_escape_action<S: 'static>(
    action: TxAction<S>,
    escape: TxAction<S>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s, event, tx| {
        if event.mods != Mods::default() {
            return false;
        }
        match event.key {
            Key::Enter => {
                if !tx.key_repeat() {
                    action(s, tx);
                }
                true
            }
            Key::Escape => {
                if !tx.key_repeat() {
                    escape(s, tx);
                }
                true
            }
            _ => false,
        }
    }
}

/// Activates a navigation link on Enter, optional Escape, and consumes Space so Rune's focus
/// fallback never triggers `on_press` on `role="link"`.
fn navigation_link_action<S: 'static>(
    action: TxAction<S>,
    escape: Option<TxAction<S>>,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    move |s, event, tx| {
        if event.mods != Mods::default() {
            return false;
        }
        match event.key {
            Key::Enter => {
                if !tx.key_repeat() {
                    action(s, tx);
                }
                true
            }
            Key::Text(ref ch) if ch == " " => true,
            Key::Escape => {
                if let Some(esc) = &escape {
                    if !tx.key_repeat() {
                        esc(s, tx);
                    }
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }
}

/// Shared right-aligned wrapping footer for modal dialogs and confirmation panels.
pub fn modal_footer(actions: impl IntoIterator<Item = El>) -> El {
    let mut footer = row()
        .full_width()
        .flex_wrap()
        .justify_end()
        .center_y()
        .gap(tokens(layout::dark()).space(Space::Sm).px());
    for action in actions {
        footer = footer.child(action);
    }
    footer
}

/// Shared two-button modal confirmation footer: cancel first, primary/destructive action trailing.
pub fn confirm_footer(cancel: El, confirm: El) -> El {
    modal_footer([cancel, confirm])
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn all_variants_share_square_corners_and_roles() {
        fn view(_: &(), cx: &mut rune::Cx<()>) -> El {
            layout::render(cx, |_| {
                rune::col()
                    .child(Button::<()>::primary("Save").key("b-primary").build())
                    .child(Button::<()>::secondary("Cancel").key("b-secondary").build())
                    .child(Button::<()>::ghost("More").key("b-ghost").build())
                    .child(Button::<()>::danger("Delete").key("b-danger").build())
                    .child(Button::<()>::link("Clear").key("b-link-btn").build())
                    .child(
                        Button::<()>::link("Release notes")
                            .navigation_link(true)
                            .key("b-link-nav")
                            .build(),
                    )
            })
        }
        for dark in [false, true] {
            let mut rt = Runtime::new((), view, (480.0, 320.0), Env::new(dark, 1.0));
            rt.frame(0.0);
            let els = rt.elements();
            for (key, expected_role) in [
                ("b-primary", "button"),
                ("b-secondary", "button"),
                ("b-ghost", "button"),
                ("b-danger", "button"),
                ("b-link-btn", "button"),
                ("b-link-nav", "link"),
            ] {
                let node = els
                    .iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .unwrap_or_else(|| panic!("missing {key}"));
                assert_eq!(node.role, expected_role, "{key} role");
                assert_eq!(node.radius, 0.0, "{key} must stay square");
            }
            let primary = els
                .iter()
                .find(|e| e.key.as_deref() == Some("b-primary"))
                .unwrap();
            let secondary = els
                .iter()
                .find(|e| e.key.as_deref() == Some("b-secondary"))
                .unwrap();
            let danger = els
                .iter()
                .find(|e| e.key.as_deref() == Some("b-danger"))
                .unwrap();
            assert_eq!(primary.rect[3], secondary.rect[3]);
            assert_eq!(secondary.rect[3], danger.rect[3]);
            let danger_label = els
                .iter()
                .find(|e| e.key.as_deref() == Some("label") && e.path.starts_with(&danger.path))
                .unwrap();
            assert_eq!(
                danger_label.text_color,
                Some(tokens(dark).color("status-error-fg"))
            );
        }
    }

    #[test]
    fn link_button_activates_on_enter_and_space_while_navigation_link_uses_enter() {
        #[derive(Default)]
        struct Hits {
            action: usize,
            nav: usize,
            disabled: usize,
        }
        fn view(_: &Hits, cx: &mut rune::Cx<Hits>) -> El {
            layout::render(cx, |_| {
                rune::col()
                    .child(
                        Button::<Hits>::link("Clear")
                            .key("act")
                            .on_press(|h| h.action += 1)
                            .build(),
                    )
                    .child(
                        Button::<Hits>::link("Docs")
                            .navigation_link(true)
                            .key("nav")
                            .on_press(|h| h.nav += 1)
                            .build(),
                    )
                    .child(
                        Button::<Hits>::link("Locked")
                            .disabled(true)
                            .key("dis")
                            .on_press(|h| h.disabled += 1)
                            .build(),
                    )
            })
        }
        let mut rt = Runtime::new(Hits::default(), view, (320.0, 200.0), Env::new(true, 1.0));
        rt.frame(0.0);

        rt.update(|_, tx| tx.focus("act", true));
        rt.frame(0.01);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        rt.frame(0.02);
        assert_eq!(rt.state.action, 2);

        rt.update(|_, tx| tx.focus("nav", true));
        rt.frame(0.03);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.key(KeyEvent {
            key: Key::Text(" ".into()),
            mods: Mods::default(),
        });
        rt.frame(0.04);
        assert_eq!(rt.state.nav, 1);

        let (dx, dy) = rt.find("dis").unwrap();
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        rt.frame(0.05);
        assert_eq!(rt.state.disabled, 0);
    }

    #[test]
    fn confirm_footer_orders_cancel_before_confirm_at_trailing_edge() {
        fn view(_: &(), cx: &mut rune::Cx<()>) -> El {
            layout::render(cx, |_| {
                confirm_footer(
                    Button::<()>::secondary("Cancel").key("cancel").build(),
                    Button::<()>::danger("Delete").key("confirm").build(),
                )
            })
        }
        let mut rt = Runtime::new((), view, (420.0, 100.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let els = rt.elements();
        let cancel = els
            .iter()
            .find(|e| e.key.as_deref() == Some("cancel"))
            .unwrap();
        let confirm = els
            .iter()
            .find(|e| e.key.as_deref() == Some("confirm"))
            .unwrap();
        assert!(cancel.rect[0] + cancel.rect[2] < confirm.rect[0]);
        assert!((confirm.rect[0] + confirm.rect[2] - 420.0).abs() <= 1.0);
    }

    #[test]
    fn focusable_disabled_button_stays_inert_and_still_handles_escape() {
        #[derive(Default)]
        struct EscState {
            pressed: usize,
            escaped: usize,
        }
        fn view(_: &EscState, cx: &mut rune::Cx<EscState>) -> El {
            layout::render(cx, |_| {
                Button::<EscState>::secondary("Locked")
                    .key("locked")
                    .disabled(true)
                    .focusable_when_disabled(true)
                    .on_press_tx(|s, _| s.pressed += 1)
                    .on_escape_opt(Some(Rc::new(|s: &mut EscState, _| s.escaped += 1)))
                    .build()
            })
        }
        let mut rt = Runtime::new(
            EscState::default(),
            view,
            (320.0, 100.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let els = rt.elements();
        let locked = els
            .iter()
            .find(|e| e.key.as_deref() == Some("locked"))
            .unwrap();
        assert!(locked.focusable);
        assert!(
            rt.accessibility_tree()
                .nodes
                .iter()
                .any(|(_, node)| node.label() == Some("Locked") && node.is_disabled())
        );

        let (x, y) = rt.find("locked").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.05);
        assert_eq!(rt.state.pressed, 0);

        rt.key_down(Key::Tab);
        rt.key_up(Key::Tab);
        rt.frame(0.05);
        assert!(
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref() == Some("locked") && e.focused)
        );

        rt.key_down(Key::Enter);
        rt.key_up(Key::Enter);
        rt.key_down(Key::Text(" ".into()));
        rt.key_up(Key::Text(" ".into()));
        rt.frame(0.05);
        assert_eq!(rt.state.pressed, 0);

        rt.key_down(Key::Escape);
        rt.key_up(Key::Escape);
        rt.frame(0.05);
        assert_eq!(rt.state.escaped, 1);
    }
}
