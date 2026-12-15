//! Single themed text-button matrix and modal footer layout for CodeNomad Rune.
//!
//! Variants map onto `rune_kit::Button` (`Primary` -> `Submit`, `Secondary` -> `Neutral`,
//! `Ghost` -> `Ghost` / `GhostMuted`, `Danger` -> `Danger`) and `rune_kit::Link` (`Link`).
//! Height tiers follow `ControlSize` from `kit.rs` with square corners (`button-radius: 0`),
//! shared focus rings, Enter + Space activation, and inert disabled states.
use crate::{
    Space, TextRole, kit,
    layout::{self, Layout, enter_action},
    primitives::{TxAction, enter_or_space_action, enter_space_or_escape_action},
    tokens,
};
use rune::{Color, Cursor, El, Icon, Key, KeyEvent, Mods, TextStyle, Tx, icon, row, text};
pub use rune_kit::ControlSize;
use rune_kit::{
    Button as KitButton, ButtonSkin, ButtonVariant as KitVariant, Kit, Link as KitLink,
    LinkUnderline, LinkVariant,
};
use std::rc::Rc;

/// Semantic text-button emphasis.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonVariant {
    /// High-emphasis action (`accent-primary`, `text-on-accent`).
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
    skin: Option<ButtonSkin>,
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
            skin: None,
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

    pub(crate) fn skin(mut self, skin: ButtonSkin) -> Self {
        self.skin = Some(skin);
        self
    }

    pub(crate) fn primary_colors(self, fill: Color, hover: Color, ink: Color) -> Self {
        self.skin(
            ButtonSkin::for_variant(&kit(layout::dark()), KitVariant::Submit)
                .fill(fill)
                .sheen(None)
                .hover(hover)
                .pressed(hover)
                .ink(ink)
                .icon(ink),
        )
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
        if self.label_with.is_some() || self.control_size == ControlSize::Mini {
            return self.build_link_multiline(dark);
        }
        let t = tokens(dark);
        let k = &*kit(dark);
        let ink = t.color("accent-primary");
        let (style, py, default_icon_side) = match self.control_size {
            ControlSize::Small => (t.text(TextRole::Small), 0.0, 12.0),
            _ => (t.text(TextRole::Body), 4.0, 14.0),
        };
        let mut link = KitLink::new(self.label.as_str())
            .variant(LinkVariant::Accent)
            .underline(LinkUnderline::Hover)
            .control_size(self.control_size)
            .font(style)
            .color(ink);
        let mut leading = self.leading;
        if let Some(glyph) = self.icon {
            let side = self.icon_size.unwrap_or(default_icon_side);
            let mut ic = icon(glyph, side).color(ink).a11y_hidden();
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
        if let Some(leading) = leading {
            link = link.leading(leading);
        }
        if let Some(trailing) = self.trailing {
            link = link.trailing(trailing);
        }
        if let Some(help) = self.help {
            link = link.help(help);
        }

        let mut btn = if self.disabled {
            let built = link.disabled(true).build(k);
            if self.focusable_when_disabled {
                // `rune_kit::Link` lacks `.aria_disabled()`, so restore focusability on the built link.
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
            let built = link
                .on_press(move |s: &mut S, tx: &mut rune::Tx| click(s, tx))
                .build(k);
            if self.navigation_link {
                built.on_key(navigation_link_action(action, self.on_escape))
            } else if self.on_escape.is_some() {
                built.on_key(enter_space_or_escape_action(action, self.on_escape))
            } else {
                built.on_key(enter_or_space_action(action))
            }
        } else {
            let mut built = link.build(k);
            if let Some(escape) = self.on_escape {
                built = built.on_key(escape_only_action(escape));
            }
            built
        };

        btn = btn.px(2.0).py(py).radius(0.0);
        if !self.navigation_link {
            btn = btn.role("button");
        }
        if let Some(a11y_label) = self.accessible_label {
            btn = btn.label(a11y_label);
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
        if let Some(key) = self.key {
            btn = btn.key(key);
        }
        if self.autofocus {
            btn = btn.autofocus();
        }
        btn
    }

    /// Fallback for wrapping `ControlSize::Mini` links and custom `label_with` renderers
    /// (`rune_kit::Link` supports single-line truncation only and lacks `.label_with()`,
    /// `.wrap()`/`.wrap_anywhere()` with per-line underline, and `.aria_disabled()`).
    fn build_link_multiline(self, dark: bool) -> El {
        let t = tokens(dark);
        let k = &*kit(dark);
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
            btn = btn
                .cursor(Cursor::Pointer)
                .hover(t.color("surface-hover-overlay"));
            if let Some(action) = self.press {
                let click = action.clone();
                btn = btn.on_press(move |s: &mut S, tx: &mut rune::Tx| click(s, tx));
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
        let k = &*kit(dark);
        let mut skin = self.skin;
        if self.variant == ButtonVariant::Secondary
            && (self.muted || self.surface != ButtonSurface::Default)
        {
            let style = skin.get_or_insert_with(|| ButtonSkin::for_variant(k, kit_variant));
            if self.muted {
                style.ink = t.color("text-secondary");
                style.icon = style.ink;
            }
            if self.surface != ButtonSurface::Default {
                style.fill = if self.surface == ButtonSurface::Canvas {
                    t.color("surface-canvas")
                } else {
                    Color::TRANSPARENT
                };
                style.hover = t.color("surface-hover");
                style.pressed = style.hover;
            }
        }

        let mut kb = KitButton::new(self.label.as_str())
            .variant(kit_variant)
            .control_size(self.control_size);
        if let Some(skin) = skin {
            kb = kb.skin(skin);
        }
        if let Some(glyph) = self.icon {
            if !self.mirror_icon_in_rtl && self.icon_size.is_none() {
                kb = kb.icon(glyph);
                if let Some(leading) = self.leading {
                    kb = kb.leading(leading);
                }
            } else {
                let side = self
                    .icon_size
                    .unwrap_or_else(|| metric_icon_size(k, self.control_size));
                let mirror = self.mirror_icon_in_rtl;
                let gap = t.space(Space::Xs).px();
                let mut prev = self.leading;
                kb = kb.leading_with(move |ink| {
                    let mut ic = icon(glyph, side).key("icon").color(ink).a11y_hidden();
                    if mirror {
                        ic = ic.mirror_in_rtl();
                    }
                    match prev.take() {
                        Some(prev) => row().center_y().gap(gap).child(prev).child(ic),
                        None => ic,
                    }
                });
            }
        } else if let Some(leading) = self.leading {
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
            let mut built = kb
                .disabled(!self.focusable_when_disabled)
                .aria_disabled(self.focusable_when_disabled)
                .build(k);
            if self.focusable_when_disabled
                && let Some(escape) = self.on_escape
            {
                built = built.on_key(escape_only_action(escape));
            }
            built
        } else if let Some(action) = self.press {
            let click = action.clone();
            let built = kb
                .on_press(move |s: &mut S, tx: &mut rune::Tx| click(s, tx))
                .build(k);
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

/// Compact bordered toolbar button resting on the canvas surface (`Small` tier).
pub fn toolbar_button<S: 'static>(
    label: impl Into<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    Button::secondary(label)
        .control_size(ControlSize::Small)
        .muted(true)
        .surface(ButtonSurface::Canvas)
        .disabled(disabled)
        .on_press_tx(press)
        .build()
}

/// Compact bordered tertiary button for status bars and filter rows (`Mini` tier, outline surface).
pub fn tertiary_button<S: 'static>(
    label: impl Into<String>,
    disabled: bool,
    press: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let label = label.into();
    let font = tokens(layout::dark()).text(TextRole::Label);
    Button::secondary(label.clone())
        .control_size(ControlSize::Mini)
        .muted(true)
        .surface(ButtonSurface::Outline)
        .label_with(move |_, ink| text(label).font(font).color(ink))
        .disabled(disabled)
        .on_press_tx(press)
        .build()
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
#[path = "button_tests.rs"]
mod tests;
