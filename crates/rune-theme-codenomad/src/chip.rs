//! Shared pill chip, semantic status badge, counter and metric chip family.
use crate::{
    Length, Space, TextRole, Tokens, kit,
    layout::{self, enter_action},
    tokens,
};
use rune::{Color, Direction, El, Icon, TextStyle, Tx, icon, row, text};
use rune_kit::Badge as KitBadge;
use std::rc::Rc;

const METRIC_CHIP_HEIGHT: f32 = 22.0;
const COMPACT_HEIGHT: f32 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChipTone {
    /// Neutral status badge (`badge-neutral-bg` / `accent-primary`).
    Neutral,
    /// Muted metadata pill (`badge-neutral-bg` / `text-secondary`).
    Metadata,
    /// Attachment pill (`attachment-chip-bg` / `accent-primary` / 1px `attachment-chip-ring`).
    Attachment,
    /// Sober inset chip (`surface-inset` / `text-primary`).
    Inset,
    /// Bordered inset chip (`surface-inset` / `text-secondary` / 1px `border-base`).
    InsetBordered,
    /// Accent-tinted inset pill with hairline border (e.g. active profile tag).
    AccentInset,
    /// Accent-tinted borderless pill (e.g. server scope badge).
    AccentSoft,
    /// Accent-ink bordered inset pill (e.g. clickable playbook chip).
    AccentOutline,
    /// High-emphasis solid accent pill (`accent-primary` / `text-on-accent`, e.g. queued badge).
    AccentSolid,
    /// Control-surface bordered badge (e.g. open project button badge).
    Control,
    /// Semantic working/running pill.
    Working,
    /// Semantic compacting pill.
    Compacting,
    /// Semantic ready/completed/success pill.
    Success,
    /// Semantic warning/paused pill.
    Warning,
    /// Semantic error/failed/retrying pill.
    Danger,
    /// Semantic permission/blocked pill.
    Permission,
    /// Semantic stopped/idle pill.
    Stopped,
    /// Explicit pre-resolved `(bg, fg, border)` colors for feature-owned semantic tones.
    Custom {
        bg: Color,
        fg: Color,
        border: Option<Color>,
    },
}

impl ChipTone {
    pub(crate) fn resolve(self, t: &Tokens, dark: bool) -> (Color, Color, Option<Color>) {
        match self {
            Self::Neutral => (t.color("badge-neutral-bg"), t.color("accent-primary"), None),
            Self::Metadata => (t.color("badge-neutral-bg"), t.color("text-secondary"), None),
            Self::Attachment => (
                t.color("attachment-chip-bg"),
                t.color("accent-primary"),
                Some(t.color("attachment-chip-ring")),
            ),
            Self::Inset => (t.color("surface-inset"), t.color("text-primary"), None),
            Self::InsetBordered => (
                t.color("surface-inset"),
                t.color("text-secondary"),
                Some(t.color("border-base")),
            ),
            Self::AccentInset => {
                let accent = t.color("accent-primary");
                let bg = crate::palettes::mix_oklab_color(
                    accent,
                    if dark { 0.14 } else { 0.12 },
                    t.color("surface-inset"),
                );
                (bg, accent, Some(t.color("border-base")))
            }
            Self::AccentSoft => {
                let accent = t.color("accent-primary");
                let bg = crate::palettes::mix_oklab_color(accent, 0.12, t.color("surface-inset"));
                (bg, accent, None)
            }
            Self::AccentOutline => (
                t.color("surface-inset"),
                t.color("accent-primary"),
                Some(t.color("border-base")),
            ),
            Self::AccentSolid => (t.color("accent-primary"), t.color("text-on-accent"), None),
            Self::Control => (
                t.color("surface-control"),
                t.color("text-secondary"),
                Some(t.color("border-base")),
            ),
            Self::Working => (
                t.color("session-status-working-bg"),
                t.color("session-status-working-fg"),
                None,
            ),
            Self::Compacting => (
                t.color("session-status-compacting-bg"),
                t.color("session-status-compacting-fg"),
                None,
            ),
            Self::Success => (t.color("status-ready-bg"), t.color("status-ready-fg"), None),
            Self::Warning => (
                t.color("status-starting-bg"),
                t.color("status-starting-fg"),
                None,
            ),
            Self::Danger => (t.color("status-error-bg"), t.color("status-error-fg"), None),
            Self::Permission => (
                t.color("session-status-permission-bg"),
                t.color("session-status-permission-fg"),
                None,
            ),
            Self::Stopped => (
                t.color("status-stopped-bg"),
                t.color("status-stopped-fg"),
                None,
            ),
            Self::Custom { bg, fg, border } => (bg, fg, border),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TextFit {
    Natural,
    Truncate,
    WrapAnywhere,
}

/// Every label takes one of these; `font` and `padding` are for the few which are not plain labels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ChipSize {
    Normal,
    /// Counts, and labels in dense rows.
    Compact,
    /// Attachments, which hold a button.
    Comfortable,
}

pub struct Chip {
    label: String,
    tone: ChipTone,
    padding: Option<(f32, f32)>,
    size: ChipSize,
    min_height: Option<f32>,
    border_layout: bool,
    square: bool,
    uppercase: bool,
    font: Option<TextStyle>,
    text_role: Option<TextRole>,
    ink_override: Option<Color>,
    leading: Option<El>,
    leading_icon: Option<(&'static Icon, f32)>,
    trailing: Option<El>,
    fit: TextFit,
    max_width: Option<f32>,
    auto_direction: bool,
    key: Option<String>,
    help: Option<String>,
    role: Option<&'static str>,
    a11y_label: Option<String>,
    hide_inner_text: bool,
    label_on_text: bool,
}

impl Chip {
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            tone: ChipTone::Neutral,
            padding: None,
            size: ChipSize::Normal,
            min_height: None,
            border_layout: false,
            square: false,
            uppercase: false,
            font: None,
            text_role: None,
            ink_override: None,
            leading: None,
            leading_icon: None,
            trailing: None,
            fit: TextFit::Natural,
            max_width: None,
            auto_direction: false,
            key: None,
            help: None,
            role: None,
            a11y_label: None,
            hide_inner_text: false,
            label_on_text: false,
        }
    }

    pub fn tone(mut self, tone: ChipTone) -> Self {
        self.tone = tone;
        self
    }

    pub(crate) fn padding(mut self, px: f32, py: f32) -> Self {
        self.padding = Some((px, py));
        self
    }

    pub fn pad_comfortable(mut self) -> Self {
        self.size = ChipSize::Comfortable;
        self
    }

    pub fn compact(mut self) -> Self {
        self.size = ChipSize::Compact;
        self
    }

    pub(crate) fn min_height(mut self, min_h: f32) -> Self {
        self.min_height = Some(min_h);
        self
    }

    pub fn border_layout(mut self) -> Self {
        self.border_layout = true;
        self
    }

    pub fn square(mut self) -> Self {
        self.square = true;
        self
    }

    pub fn uppercase(mut self) -> Self {
        self.uppercase = true;
        self
    }

    pub(crate) fn font(mut self, font: TextStyle) -> Self {
        self.font = Some(font);
        self
    }

    pub fn text_role(mut self, role: TextRole) -> Self {
        self.text_role = Some(role);
        self
    }

    pub(crate) fn ink(mut self, color: Color) -> Self {
        self.ink_override = Some(color);
        self
    }

    pub fn leading(mut self, el: El) -> Self {
        self.leading = Some(el);
        self
    }

    pub(crate) fn leading_icon(mut self, glyph: &'static Icon, size: f32) -> Self {
        self.leading_icon = Some((glyph, size));
        self
    }

    pub fn trailing(mut self, el: El) -> Self {
        self.trailing = Some(el);
        self
    }

    pub fn truncate(mut self) -> Self {
        self.fit = TextFit::Truncate;
        self
    }

    pub(crate) fn max_width(mut self, max_w: f32) -> Self {
        self.max_width = Some(max_w);
        self.fit = TextFit::Truncate;
        self
    }

    pub fn wrap_anywhere(mut self) -> Self {
        self.fit = TextFit::WrapAnywhere;
        self
    }

    pub fn auto_direction(mut self) -> Self {
        self.auto_direction = true;
        self
    }

    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    pub fn help(mut self, tip: impl Into<String>) -> Self {
        self.help = Some(tip.into());
        self
    }

    pub fn live_status(mut self) -> Self {
        self.role = Some("status");
        self
    }

    pub fn role(mut self, role: &'static str) -> Self {
        self.role = Some(role);
        self
    }

    pub fn a11y_label(mut self, label: impl Into<String>) -> Self {
        self.a11y_label = Some(label.into());
        self
    }

    pub fn hide_inner_text(mut self) -> Self {
        self.hide_inner_text = true;
        self
    }

    /// Put original-case `.label(...)` on the inner text node (e.g. uppercase inline todo pills).
    pub fn label_on_text(mut self) -> Self {
        self.label_on_text = true;
        self
    }

    fn resolve(&self, dark: bool) -> ResolvedChip {
        let t = tokens(dark);
        let (bg, resolved_fg, border) = self.tone.resolve(t, dark);
        let fg = self.ink_override.unwrap_or(resolved_fg);
        let (px, py) = self.padding.unwrap_or_else(|| match self.size {
            ChipSize::Normal => (t.space(Space::Sm).px(), t.space(Space::Xxs).px()),
            ChipSize::Compact => (6.0, 0.0),
            ChipSize::Comfortable => (t.space(Space::Sm).px(), t.space(Space::Xs).px()),
        });
        let radius = if self.square {
            0.0
        } else {
            t.length(Length::ChipRadius).px()
        };
        let display = if self.uppercase {
            self.label.to_uppercase()
        } else {
            self.label.clone()
        };
        ResolvedChip {
            t,
            bg,
            fg,
            border,
            px,
            py,
            radius,
            display,
        }
    }

    /// Non-interactive and button chips expressible natively on `rune_kit::Badge`.
    ///
    /// Chips needing a per-label `max_width` cap (attachment filename chips) or original-case
    /// `.label(...)` directly on the inner text node stay on [`Self::build_custom`].
    fn can_use_kit_badge(&self) -> bool {
        self.max_width.is_none() && !self.label_on_text
    }

    fn build_badge(self, dark: bool) -> El {
        let resolved = self.resolve(dark);
        let k = kit(dark);
        let has_slot =
            self.leading.is_some() || self.leading_icon.is_some() || self.trailing.is_some();
        let mut badge = KitBadge::new(resolved.display)
            .colors(resolved.bg, resolved.fg, resolved.border)
            .role(self.role);
        if let Some(font) = self.font {
            badge = badge.font(font);
        } else if self.size == ChipSize::Compact {
            badge = badge
                .font(TextStyle::new(10.0, resolved.t.number("font-weight-medium").px()).lh(10.0));
        } else if let Some(role) = self.text_role {
            badge = badge.font(resolved.t.text(role));
        } else if self.fit == TextFit::WrapAnywhere {
            let size = resolved.t.number("font-size-xs").px();
            badge = badge.font(TextStyle::new(
                size,
                resolved.t.number("font-weight-medium").px(),
            ));
        }
        badge = match self.fit {
            TextFit::Natural => badge,
            TextFit::Truncate => badge.truncate(),
            TextFit::WrapAnywhere => badge.wrap_anywhere(),
        };
        if self.auto_direction {
            badge = badge.dir(Direction::Auto);
        }
        let has_a11y_label = self
            .a11y_label
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty());
        if let Some(a11y) = self.a11y_label {
            badge = badge.a11y_label(a11y);
        }
        if let Some(el) = self.leading {
            badge = badge.leading(el);
        } else if let Some((glyph, size)) = self.leading_icon {
            if (size - k.text_size(12.0)).abs() <= 0.01 {
                badge = badge.icon(glyph);
            } else {
                badge = badge.leading(icon(glyph, size).color(resolved.fg).a11y_hidden());
            }
        }
        if let Some(trailing) = self.trailing {
            badge = badge.trailing(trailing).a11y_children(true);
        }
        let mut el = badge
            .build(&k)
            // The size of its text, even in a column, which stretches its children.
            .w_fit()
            .h_fit()
            .px(resolved.px)
            .py(resolved.py)
            .radius(resolved.radius);
        if self.fit != TextFit::Natural {
            el = el.shrink().min_w(0.0);
        }
        if has_slot {
            el = el.gap(resolved.t.space(Space::Xs).px());
        }
        if let Some(min_h) = self.min_height {
            el = el.min_h(min_h);
        }
        if self.size == ChipSize::Compact {
            el = el.h(COMPACT_HEIGHT).min_w(COMPACT_HEIGHT).justify_center();
        }
        if let Some(border_color) = resolved.border {
            el = el.border(1.0, border_color);
            if self.border_layout {
                el = el.border_layout();
            }
        }
        if let Some(key) = self.key {
            el = el.key(key);
        }
        if let Some(help) = self.help {
            el = el.help(help);
        }
        if self.hide_inner_text && self.role.is_none() && !has_a11y_label {
            el = el.a11y_hidden();
        }
        el
    }

    fn build_custom(self, dark: bool) -> El {
        let resolved = self.resolve(dark);
        let t = resolved.t;
        let fg = resolved.fg;
        let leading = self.leading.or_else(|| {
            self.leading_icon
                .map(|(glyph, size)| icon(glyph, size).color(fg).a11y_hidden())
        });
        let mut label_el = text(resolved.display).color(fg);
        if let Some(font) = self.font {
            label_el = label_el.font(font);
        } else if let Some(role) = self.text_role {
            label_el = label_el.font(t.text(role));
        } else {
            let size = t.number("font-size-xs").px();
            label_el = label_el.font(TextStyle::new(size, t.number("font-weight-medium").px()));
        }
        match self.fit {
            TextFit::Natural => {}
            TextFit::Truncate => {
                label_el = label_el.shrink().min_w(0.0).truncate();
                if let Some(max_w) = self.max_width {
                    label_el = label_el.max_w(max_w);
                }
            }
            TextFit::WrapAnywhere => {
                label_el = label_el.shrink().min_w(0.0).wrap_anywhere();
            }
        }
        if self.auto_direction {
            label_el = label_el.dir(Direction::Auto);
        }
        if self.label_on_text {
            label_el = label_el.label(self.label);
        }
        if self.hide_inner_text {
            label_el = label_el.a11y_hidden();
        }

        let mut chip = row()
            .w_fit()
            .center_y()
            .px(resolved.px)
            .py(resolved.py)
            .radius(resolved.radius)
            .fill(resolved.bg);
        if self.fit != TextFit::Natural {
            chip = chip.shrink().min_w(0.0);
        }
        if leading.is_some() || self.trailing.is_some() {
            chip = chip.gap(t.space(Space::Xs).px());
        }
        if let Some(min_h) = self.min_height {
            chip = chip.min_h(min_h);
        }
        if let Some(border_color) = resolved.border {
            chip = chip.border(1.0, border_color);
            if self.border_layout {
                chip = chip.border_layout();
            }
        }
        if let Some(key) = self.key {
            chip = chip.key(key);
        }
        if let Some(help) = self.help {
            chip = chip.help(help);
        }
        if let Some(role) = self.role {
            chip = chip.role(role);
        }
        if let Some(a11y) = self.a11y_label {
            chip = chip.label(a11y);
        }
        chip.children(leading)
            .child(label_el)
            .children(self.trailing)
    }

    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    pub fn build_for(self, dark: bool) -> El {
        if self.can_use_kit_badge() {
            self.build_badge(dark)
        } else {
            self.build_custom(dark)
        }
    }

    /// Interactive chip button (e.g. clearable status pill, playbook chip, open project badge).
    pub fn build_button<S: 'static>(
        mut self,
        a11y_label: &str,
        disabled: bool,
        hover_fill: Option<Color>,
        focus_ring: bool,
        press: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> El {
        let dark = layout::dark();
        let t = tokens(dark);
        self.role = Some("button");
        self.a11y_label = Some(a11y_label.to_owned());
        let mut chip = self.build_for(dark).disabled(disabled);
        if !disabled {
            let action = Rc::new(press);
            let on_press = action.clone();
            chip = chip
                .hover(hover_fill.unwrap_or_else(|| t.color("surface-hover-overlay")))
                .on_press(move |s: &mut S, tx: &mut rune::Tx| on_press(s, tx))
                .on_key(enter_action(action));
            if focus_ring {
                chip = chip.focusable(true).focus_ring(
                    t.metric("windowIconFocus", "outlineWidth").px(),
                    t.metric("windowIconFocus", "outlineOffset").px(),
                    t.color("accent-primary"),
                );
            }
        }
        chip
    }
}

struct ResolvedChip {
    t: &'static Tokens,
    bg: Color,
    fg: Color,
    border: Option<Color>,
    px: f32,
    py: f32,
    radius: f32,
    display: String,
}

/// Neutral pill status badge (`role="status"`, `--chip-radius`).
pub fn status_badge(label: &str) -> El {
    Chip::new(label)
        .tone(ChipTone::Neutral)
        .live_status()
        .build()
}

/// Neutral pill metadata chip (non-live roles, templates, agent/model tags).
pub fn metadata(label: &str) -> El {
    Chip::new(label).tone(ChipTone::Metadata).truncate().build()
}

/// Compact pill counter for collapsible section headers.
pub fn section_counter(count: usize, a11y_hidden: bool) -> El {
    let t = tokens(layout::dark());
    let mut chip = Chip::new(count.to_string())
        .tone(ChipTone::InsetBordered)
        .ink(t.color("text-muted"))
        .compact()
        .border_layout();
    if a11y_hidden {
        chip = chip.hide_inner_text();
    }
    let mut counter = chip
        .build()
        .opacity(t.metric("gitSectionCount", "opacity").px());
    if a11y_hidden {
        counter = counter.a11y_hidden();
    }
    counter
}

/// Compact small-caps token/cost metric chip (`ENTRÉE 669K`, `COÛT Inclus`).
pub fn metric(label: &str, value: &str, full: &str) -> El {
    let t = tokens(layout::dark());
    let caption = format!("{label}: {full}");
    let label_font = TextStyle::new(9.0, t.number("font-weight-medium").px());
    let value_font = TextStyle::new(10.0, t.number("font-weight-semibold").px());
    row()
        .min_h(METRIC_CHIP_HEIGHT)
        .items_center()
        .gap(5.0)
        .px(t.space(Space::Sm).px())
        .py(t.space(Space::Xxs).px())
        .radius(t.length(Length::ChipRadius).px())
        .border(1.0, t.color("border-base"))
        .border_layout()
        .label(caption.clone())
        .help(caption)
        .child(
            text(label.to_uppercase())
                .font(label_font)
                .color(t.color("text-muted")),
        )
        .child(text(value).font(value_font).color(t.color("text-primary")))
}

#[cfg(test)]
#[path = "chip_tests.rs"]
mod tests;
