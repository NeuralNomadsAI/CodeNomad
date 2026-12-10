//! Shared pill chip, semantic status badge, counter and metric chip family.
use crate::{
    Length, Space, TextRole, Tokens,
    layout::{self, enter_action},
    tokens,
};
use rune::{Color, Direction, El, Icon, TextStyle, Tx, icon, row, text};
use std::rc::Rc;

const METRIC_CHIP_HEIGHT: f32 = 22.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ChipTone {
    /// Neutral status badge (`badge-neutral-bg` / `badge-neutral-text`).
    Neutral,
    /// Muted metadata pill (`badge-neutral-bg` / `text-secondary`).
    Metadata,
    /// Attachment pill (`attachment-chip-bg` / `attachment-chip-text` / 1px `attachment-chip-ring`).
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
    /// High-emphasis solid accent pill (`accent-primary` / `text-inverted`, e.g. queued badge).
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
    pub fn resolve(self, t: &Tokens, dark: bool) -> (Color, Color, Option<Color>) {
        match self {
            Self::Neutral => (
                t.color("badge-neutral-bg"),
                t.color("badge-neutral-text"),
                None,
            ),
            Self::Metadata => (t.color("badge-neutral-bg"), t.color("text-secondary"), None),
            Self::Attachment => (
                t.color("attachment-chip-bg"),
                t.color("attachment-chip-text"),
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
            Self::AccentSolid => (t.color("accent-primary"), t.color("text-inverted"), None),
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

pub struct Chip {
    label: String,
    tone: ChipTone,
    padding: Option<(f32, f32)>,
    comfortable: bool,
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
            comfortable: false,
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

    pub fn padding(mut self, px: f32, py: f32) -> Self {
        self.padding = Some((px, py));
        self
    }

    pub fn pad_comfortable(mut self) -> Self {
        self.comfortable = true;
        self
    }

    pub fn min_height(mut self, min_h: f32) -> Self {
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

    pub fn font(mut self, font: TextStyle) -> Self {
        self.font = Some(font);
        self
    }

    pub fn text_role(mut self, role: TextRole) -> Self {
        self.text_role = Some(role);
        self
    }

    pub fn ink(mut self, color: Color) -> Self {
        self.ink_override = Some(color);
        self
    }

    pub fn leading(mut self, el: El) -> Self {
        self.leading = Some(el);
        self
    }

    pub fn leading_icon(mut self, glyph: &'static Icon, size: f32) -> Self {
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

    pub fn max_width(mut self, max_w: f32) -> Self {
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

    fn build_shell(self, dark: bool) -> (El, &'static Tokens, Color) {
        let t = tokens(dark);
        let (bg, resolved_fg, border) = self.tone.resolve(t, dark);
        let fg = self.ink_override.unwrap_or(resolved_fg);
        let (px, py) = self.padding.unwrap_or_else(|| {
            if self.comfortable {
                (t.space(Space::Sm).px(), t.space(Space::Xs).px())
            } else {
                (t.space(Space::Sm).px(), t.space(Space::Xxs).px())
            }
        });
        let radius = if self.square {
            0.0
        } else {
            t.length(Length::ChipRadius).px()
        };
        let leading = self.leading.or_else(|| {
            self.leading_icon
                .map(|(glyph, size)| icon(glyph, size).color(fg).a11y_hidden())
        });
        let display = if self.uppercase {
            self.label.to_uppercase()
        } else {
            self.label.clone()
        };
        let mut label_el = text(display).color(fg);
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
            label_el = label_el.label(self.label.clone());
        }
        if self.hide_inner_text {
            label_el = label_el.a11y_hidden();
        }

        let mut chip = row().center_y().px(px).py(py).radius(radius).fill(bg);
        if self.fit != TextFit::Natural {
            chip = chip.shrink().min_w(0.0);
        }
        if leading.is_some() || self.trailing.is_some() {
            chip = chip.gap(t.space(Space::Xs).px());
        }
        if let Some(min_h) = self.min_height {
            chip = chip.min_h(min_h);
        }
        if let Some(border_color) = border {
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
        chip = chip
            .children(leading)
            .child(label_el)
            .children(self.trailing);
        (chip, t, fg)
    }

    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    pub fn build_for(self, dark: bool) -> El {
        self.build_shell(dark).0
    }

    /// Interactive chip button (e.g. clearable status pill, playbook chip, open project badge).
    pub fn build_button<S: 'static>(
        self,
        a11y_label: &str,
        disabled: bool,
        hover_fill: Option<Color>,
        focus_ring: bool,
        press: impl Fn(&mut S, &mut Tx) + 'static,
    ) -> El {
        let dark = layout::dark();
        let (mut chip, t, _) = self.build_shell(dark);
        chip = chip.role("button").label(a11y_label).disabled(disabled);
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
                    -1.0,
                    t.color("accent-primary"),
                );
            }
        }
        chip
    }
}

/// Neutral pill status badge (`role="status"`, `--chip-radius`).
pub fn status_badge(label: &str) -> El {
    Chip::new(label)
        .tone(ChipTone::Neutral)
        .pad_comfortable()
        .live_status()
        .build()
}

/// Neutral pill metadata chip (non-live roles, templates, agent/model tags).
pub fn metadata(label: &str) -> El {
    let t = tokens(layout::dark());
    let size = t.number("font-size-xs").px();
    let lh = (size * t.number("line-height-tight").px()).ceil();
    Chip::new(label)
        .tone(ChipTone::Metadata)
        .font(TextStyle::new(size, t.number("font-weight-medium").px()).lh(lh))
        .truncate()
        .build()
}

/// Compact pill counter for collapsible section headers (`gitSectionCount` metrics).
pub fn section_counter(count: usize, a11y_hidden: bool) -> El {
    let t = tokens(layout::dark());
    let m = |property| t.metric("gitSectionCount", property).px();
    let mut counter = text(count.to_string())
        .font(
            TextStyle::new(m("fontSize"), t.number("font-weight-regular").px()).lh(m("lineHeight")),
        )
        .color(t.color("text-muted"))
        .fill(t.color("surface-inset"))
        .radius(t.length(Length::ChipRadius).px())
        .opacity(m("opacity"))
        .px(m("paddingLeft"))
        .py(m("paddingTop"))
        .border(m("borderTopWidth"), t.color("border-base"))
        .border_layout();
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
        .py(2.0)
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
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn chips_preserve_pill_radius_semantic_tones_and_status_role() {
        for dark in [false, true] {
            let t = tokens(dark);
            let mut rt = Runtime::new(
                (),
                |_, cx| {
                    layout::render(cx, |_| {
                        row()
                            .child(status_badge("Applying").key("status"))
                            .child(metadata("Explore").key("meta"))
                            .child(metric("Input", "669K", "669,000").key("metric"))
                            .child(section_counter(3, true).key("counter"))
                    })
                },
                (400.0, 60.0),
                Env::new(dark, 1.0),
            );
            rt.frame(0.0);
            let els = rt.elements();
            let pill = t.length(Length::ChipRadius).px();
            let status = els
                .iter()
                .find(|n| n.key.as_deref() == Some("status"))
                .expect("status chip");
            assert_eq!(status.radius, pill);
            assert_eq!(status.role, "status");
            assert_eq!(status.fill, t.color("badge-neutral-bg"));

            let meta = els
                .iter()
                .find(|n| n.key.as_deref() == Some("meta"))
                .expect("meta chip");
            assert_eq!(meta.radius, pill);
            assert_ne!(meta.role, "status");

            let m = els
                .iter()
                .find(|n| n.key.as_deref() == Some("metric"))
                .expect("metric chip");
            assert_eq!(m.radius, pill);

            let c = els
                .iter()
                .find(|n| n.key.as_deref() == Some("counter"))
                .expect("counter chip");
            assert_eq!(c.radius, pill);
        }
    }
}
