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

    fn resolve(&self, dark: bool) -> ResolvedChip {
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

    /// Non-interactive chips expressible natively on `rune_kit::Badge` at pinned `51bc5b5`.
    ///
    /// `rune_kit::Badge` always emits `role("status")` with `a11y_hidden` inner text/slots and
    /// `k.ty.small_medium`. Chips needing custom typography, text-fit/direction rules, non-live
    /// visible text, or accessible trailing controls stay on [`Self::build_custom`].
    fn can_use_kit_badge(&self) -> bool {
        let a11y_matches_badge = self.role == Some("status")
            || (self.hide_inner_text && self.role.is_none() && self.a11y_label.is_none());
        self.font.is_none()
            && self.text_role.is_none()
            && self.fit == TextFit::Natural
            && !self.auto_direction
            && !self.label_on_text
            && self.trailing.is_none()
            && a11y_matches_badge
    }

    fn build_badge(self, dark: bool) -> El {
        let resolved = self.resolve(dark);
        let k = kit(dark);
        let has_leading = self.leading.is_some() || self.leading_icon.is_some();
        let mut badge =
            KitBadge::new(resolved.display).colors(resolved.bg, resolved.fg, resolved.border);
        if let Some(el) = self.leading {
            badge = badge.leading(el);
        } else if let Some((glyph, size)) = self.leading_icon {
            if (size - k.text_size(12.0)).abs() <= 0.01 {
                badge = badge.icon(glyph);
            } else {
                badge = badge.leading(icon(glyph, size).color(resolved.fg));
            }
        }
        let mut el = badge
            .build(&k)
            .h_fit()
            .px(resolved.px)
            .py(resolved.py)
            .radius(resolved.radius);
        if has_leading {
            el = el.gap(resolved.t.space(Space::Xs).px());
        }
        if let Some(min_h) = self.min_height {
            el = el.min_h(min_h);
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
        if let Some(a11y) = self.a11y_label {
            el = el.label(a11y);
        }
        if self.hide_inner_text && self.role.is_none() {
            el = el.a11y_hidden();
        }
        el
    }

    fn build_custom(self, dark: bool) -> (El, &'static Tokens) {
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
        chip = chip
            .children(leading)
            .child(label_el)
            .children(self.trailing);
        (chip, t)
    }

    pub fn build(self) -> El {
        self.build_for(layout::dark())
    }

    pub fn build_for(self, dark: bool) -> El {
        if self.can_use_kit_badge() {
            self.build_badge(dark)
        } else {
            self.build_custom(dark).0
        }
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
        let (mut chip, t) = self.build_custom(dark);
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
    use crate::shell::{
        icons,
        notices::sidebar::{
            ClearAction, SessionBadgeKind, SessionRowSlots, session_row, session_status_pill,
        },
    };
    use rune::{Env, Key, KeyEvent, Mods, Runtime, col};
    use serde_json::Value;
    use std::borrow::Cow;

    fn find_a11y<'a>(node: &'a Value, key: &str) -> Option<&'a Value> {
        if node.get("key").and_then(Value::as_str) == Some(key) {
            return Some(node);
        }
        node.get("children")?
            .as_array()?
            .iter()
            .find_map(|child| find_a11y(child, key))
    }

    fn has_state(node: &Value, state: &str) -> bool {
        node.get("states")
            .and_then(Value::as_array)
            .is_some_and(|states| states.iter().any(|s| s == state))
    }

    #[test]
    fn status_badge_exposes_polite_live_status_and_hides_decorative_children() {
        let mut rt = Runtime::new(
            "Syncing",
            |status, cx| {
                layout::render(cx, |_| {
                    col()
                        .w_full()
                        .h_full()
                        .items_start()
                        .gap(4.0)
                        .child(status_badge(status).key("live-badge"))
                        .child(
                            Chip::new("Alert")
                                .key("icon-status")
                                .tone(ChipTone::Permission)
                                .leading_icon(&icons::SHIELD_ALERT, 12.0)
                                .uppercase()
                                .a11y_label("Needs permission")
                                .help("Approve action")
                                .live_status()
                                .build(),
                        )
                        .child(
                            Chip::new("3")
                                .key("hidden-count")
                                .tone(ChipTone::AccentSoft)
                                .hide_inner_text()
                                .build(),
                        )
                })
            },
            (320.0, 140.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let live = find_a11y(&tree, "live-badge").expect("live status badge");
        assert_eq!(live["role"], "status");
        assert_eq!(live["name"], "Syncing");
        assert!(has_state(live, "live-polite"));
        assert!(live["children"].is_null());

        let icon_status = find_a11y(&tree, "icon-status").expect("icon status badge");
        assert_eq!(icon_status["role"], "status");
        assert_eq!(icon_status["name"], "Needs permission");
        assert_eq!(icon_status["description"], "Approve action");
        assert!(has_state(icon_status, "live-polite"));
        assert!(icon_status["children"].is_null());

        assert!(find_a11y(&tree, "hidden-count").is_none());

        rt.update(|status, _| *status = "Ready");
        rt.frame(0.016);
        let updated_tree = rt.accessibility_json();
        let updated = find_a11y(&updated_tree, "live-badge").expect("updated status badge");
        assert_eq!(updated["name"], "Ready");
    }

    #[test]
    fn truncated_metadata_chip_preserves_full_text_without_live_status() {
        const LONG_LABEL: &str = "very-long-metadata-identifier-that-must-truncate";
        let mut rt = Runtime::new(
            (),
            |_, cx| {
                layout::render(cx, |_| {
                    col().w_full().h_full().items_start().child(
                        Chip::new(LONG_LABEL)
                            .key("meta-trunc")
                            .tone(ChipTone::Metadata)
                            .max_width(60.0)
                            .help(LONG_LABEL)
                            .build(),
                    )
                })
            },
            (200.0, 80.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let meta = find_a11y(&tree, "meta-trunc").expect("metadata chip in a11y tree");
        assert_ne!(meta["role"], "status");
        assert!(!has_state(meta, "live-polite"));

        let els = rt.elements();
        let meta_el = els
            .iter()
            .find(|e| e.key.as_deref() == Some("meta-trunc"))
            .expect("metadata chip element");
        let prefix = format!("{}/", meta_el.path);
        let text_el = els
            .iter()
            .find(|e| e.path.starts_with(&prefix) && e.text.is_some())
            .expect("metadata chip text element");
        assert!(text_el.truncate);
        assert!(text_el.text_cut);
        assert_eq!(text_el.text.as_deref(), Some(LONG_LABEL));
    }

    #[test]
    fn interactive_chip_button_activates_by_pointer_and_enter_and_respects_disabled() {
        #[derive(Default)]
        struct App {
            active_clicks: usize,
            disabled_clicks: usize,
        }

        let mut rt = Runtime::new(
            App::default(),
            |_, cx| {
                layout::render(cx, |_| {
                    col()
                        .w_full()
                        .h_full()
                        .items_start()
                        .gap(6.0)
                        .child(
                            Chip::new("Playbook")
                                .key("btn-active")
                                .tone(ChipTone::AccentOutline)
                                .build_button(
                                    "Open playbook",
                                    false,
                                    None,
                                    true,
                                    |s: &mut App, _| s.active_clicks += 1,
                                ),
                        )
                        .child(
                            Chip::new("Locked")
                                .key("btn-disabled")
                                .tone(ChipTone::Control)
                                .build_button(
                                    "Locked action",
                                    true,
                                    None,
                                    true,
                                    |s: &mut App, _| s.disabled_clicks += 1,
                                ),
                        )
                })
            },
            (240.0, 120.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let active = find_a11y(&tree, "btn-active").expect("active button chip");
        assert_eq!(active["role"], "button");
        assert_eq!(active["name"], "Open playbook");
        assert!(!has_state(active, "disabled"));

        let disabled = find_a11y(&tree, "btn-disabled").expect("disabled button chip");
        assert_eq!(disabled["role"], "button");
        assert_eq!(disabled["name"], "Locked action");
        assert!(has_state(disabled, "disabled"));

        let (x, y) = rt.find("btn-active").expect("active chip rect");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.016);
        assert_eq!(rt.state.active_clicks, 1);

        rt.update(|_, tx| tx.focus("btn-active", true));
        rt.frame(0.016);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.active_clicks, 2);

        let (dx, dy) = rt.find("btn-disabled").expect("disabled chip rect");
        rt.pointer_down(dx, dy);
        rt.pointer_up(dx, dy);
        rt.frame(0.016);
        assert_eq!(rt.state.disabled_clicks, 0);
    }

    #[test]
    fn clearable_status_pill_isolated_from_row_selection_while_non_clearable_selects_row() {
        #[derive(Default)]
        struct App {
            cleared: usize,
            selected_clearable_row: usize,
            selected_live_row: usize,
        }

        let mut rt = Runtime::new(
            App::default(),
            |_, cx| {
                layout::render(cx, |_| {
                    let on_clear: ClearAction<App> = Rc::new(|s: &mut App, _| s.cleared += 1);
                    let clear_pill = session_status_pill(
                        "pill-clearable",
                        SessionBadgeKind::Idle,
                        "Idle",
                        Some("Clear status"),
                        Some("Clear Idle"),
                        Some(on_clear),
                    );
                    let live_pill = session_status_pill::<App>(
                        "pill-live",
                        SessionBadgeKind::Working,
                        "Working",
                        None,
                        None,
                        None,
                    );
                    col()
                        .w_full()
                        .h_full()
                        .child(session_row(
                            "row-clearable",
                            "Session Alpha",
                            false,
                            false,
                            false,
                            false,
                            false,
                            false,
                            SessionRowSlots {
                                status_pill: Some((clear_pill, Cow::Borrowed("Idle"))),
                                status_clearable: true,
                                ..SessionRowSlots::default()
                            },
                            |s: &mut App, _| s.selected_clearable_row += 1,
                        ))
                        .child(session_row(
                            "row-live",
                            "Session Beta",
                            false,
                            false,
                            false,
                            true,
                            false,
                            false,
                            SessionRowSlots {
                                status_pill: Some((live_pill, Cow::Borrowed("Working"))),
                                status_clearable: false,
                                ..SessionRowSlots::default()
                            },
                            |s: &mut App, _| s.selected_live_row += 1,
                        ))
                })
            },
            (crate::shell::PANEL_MIN[0], 140.0),
            Env::new(true, 1.0),
        );
        rt.frame(0.0);

        let tree = rt.accessibility_json();
        let clear_node = find_a11y(&tree, "pill-clearable").expect("clearable pill a11y");
        assert_eq!(clear_node["role"], "button");
        assert_eq!(clear_node["name"], "Clear Idle");

        let live_node = find_a11y(&tree, "pill-live").expect("live pill a11y");
        assert_eq!(live_node["role"], "status");
        assert_eq!(live_node["name"], "Working");
        assert!(has_state(live_node, "live-polite"));

        let (cx, cy) = rt.find("pill-clearable").expect("clearable pill hit");
        rt.pointer_down(cx, cy);
        rt.pointer_up(cx, cy);
        rt.frame(0.016);
        assert_eq!(rt.state.cleared, 1);
        assert_eq!(rt.state.selected_clearable_row, 0);

        rt.update(|_, tx| tx.focus("pill-clearable", true));
        rt.frame(0.016);
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(0.016);
        assert_eq!(rt.state.cleared, 2);
        assert_eq!(rt.state.selected_clearable_row, 0);

        let (lx, ly) = rt.find("pill-live").expect("live pill hit");
        rt.pointer_down(lx, ly);
        rt.pointer_up(lx, ly);
        rt.frame(0.016);
        assert_eq!(rt.state.selected_live_row, 1);
    }
}
