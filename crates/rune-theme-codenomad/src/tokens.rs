use crate::{document, theme};
use rune::{Color, TextStyle};
use serde_json::Value;

/// Zero separation for selectors, pickers and titlebar menus that attach flush to their trigger.
pub(crate) const POPOVER_ATTACHED_GAP: f32 = 0.0;

/// A generated visual quantity; callers cannot manufacture one from a number.
/// ```compile_fail
/// let invented = rune_theme_codenomad::Dimension(17.0);
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Dimension(f32);
impl Dimension {
    pub fn px(self) -> f32 {
        self.0
    }
}
#[derive(Clone, Copy)]
pub enum Space {
    Xxs,
    Xs,
    Sm,
    Md,
    Lg,
    Xl,
}
#[derive(Clone, Copy)]
pub(crate) enum Length {
    Chrome,
    PanelHeader,
    ControlSmall,
    Control,
    Selector,
    TouchTarget,
    TouchCompact,
    Scrollbar,
    IconButton,
    Icon,
    ButtonPadX,
    ChipRadius,
}
#[derive(Clone, Copy)]
pub enum TextRole {
    Body,
    Button,
    SecondaryButton,
    Small,
    Caption,
    UiSmall,
    Label,
    Title,
    Heading,
    Mono,
    MonoSmall,
}
#[derive(Clone, Copy)]
pub(crate) enum MotionRole {
    Control,
    Disclosure,
}
pub struct Tokens {
    dark: bool,
}
pub fn tokens(dark: bool) -> &'static Tokens {
    static LIGHT: Tokens = Tokens { dark: false };
    static DARK: Tokens = Tokens { dark: true };
    if dark { &DARK } else { &LIGHT }
}
pub(crate) fn danger_icon_colors() -> [Color; 3] {
    static COLORS: std::sync::OnceLock<[Color; 3]> = std::sync::OnceLock::new();
    *COLORS.get_or_init(|| {
        ["hover", "pressed", "ink"].map(|role| {
            document()["dangerIcon"][role]
                .as_str()
                .and_then(rune::color::hex)
                .expect("danger icon color")
        })
    })
}
/// Scales an accent rest/hover pair to the shared active icon-toggle fills
/// (80% opacity at rest, 90% opacity on hover).
pub(crate) fn icon_toggle_active_fills_from(rest: Color, hover: Color) -> (Color, Color) {
    (
        Color {
            a: rest.a * 0.80,
            ..rest
        },
        Color {
            a: hover.a * 0.90,
            ..hover
        },
    )
}

impl Tokens {
    pub(crate) fn mode(&self) -> &'static str {
        if self.dark { "dark" } else { "light" }
    }
    pub fn color(&self, name: &str) -> Color {
        theme(self.dark).color(name)
    }
    /// Active icon-toggle rest fill (`accent-primary` at 80% opacity) and hover fill
    /// (`accent-hover` at 90% opacity).
    pub(crate) fn icon_toggle_active_fills(&self) -> (Color, Color) {
        icon_toggle_active_fills_from(self.color("accent-primary"), self.color("accent-hover"))
    }
    /// Standard small separation for floating popovers, overflow menus and tooltips (`4px`).
    pub(crate) fn popover_gap(&self) -> f32 {
        self.metric("actionMenu", "gutter").px()
    }
    /// Panel-popover separation (`6px`, `--space-xs + --space-2xs`) matching Solid's
    /// `transcript-filters.tsx` (`gutter={6}`) and `.attachment-chip-preview` (`calc(100% + 6px)`).
    pub(crate) fn popover_panel_gap(&self) -> f32 {
        self.space(Space::Xs).px() + self.space(Space::Xxs).px()
    }
    fn scoped_value(&self, section: &str, name: &str) -> Option<&'static Value> {
        let section = &document()[section];
        section[self.mode()]
            .get(name)
            .or_else(|| section["shared"].get(name))
    }
    fn metric_value(&self, component: &str, property: &str) -> Option<&'static Value> {
        let metrics = &document()["metrics"];
        metrics[self.mode()][component]
            .get(property)
            .or_else(|| metrics["shared"][component].get(property))
    }
    pub fn number(&self, name: &str) -> Dimension {
        Dimension(
            self.scoped_value("numbers", name)
                .and_then(Value::as_f64)
                .unwrap_or_else(|| panic!("No generated numerical token {name}"))
                as f32,
        )
    }
    pub fn string(&self, name: &str) -> &'static str {
        self.scoped_value("strings", name)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("No generated CSS token {name}"))
    }
    pub fn metric(&self, component: &str, property: &str) -> Dimension {
        Dimension(
            self.metric_value(component, property)
                .and_then(Value::as_f64)
                .unwrap_or_else(|| panic!("No numerical CSS metric {component}.{property}"))
                as f32,
        )
    }
    pub fn metric_string(&self, component: &str, property: &str) -> &'static str {
        self.metric_value(component, property)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("No CSS metric {component}.{property}"))
    }
    pub fn space(&self, value: Space) -> Dimension {
        self.number(match value {
            Space::Xxs => "space-2xs",
            Space::Xs => "space-xs",
            Space::Sm => "space-sm",
            Space::Md => "space-md",
            Space::Lg => "space-lg",
            Space::Xl => "space-xl",
        })
    }
    pub(crate) fn length(&self, value: Length) -> Dimension {
        self.number(match value {
            Length::Chrome => "chrome-height",
            Length::PanelHeader => "panel-header-height",
            Length::ControlSmall => "control-height-sm",
            Length::Control => "control-height",
            Length::Selector => "selector-height",
            Length::TouchTarget => "touch-target-size",
            Length::TouchCompact => "touch-target-size-compact",
            Length::Scrollbar => "scrollbar-size",
            Length::IconButton => "icon-button-size",
            Length::Icon => "icon-size",
            Length::ButtonPadX => "button-padding-x",
            Length::ChipRadius => "chip-radius",
        })
    }
    pub fn text(&self, role: TextRole) -> TextStyle {
        let named = match role {
            TextRole::Button => Some("button"),
            TextRole::SecondaryButton => Some("secondary"),
            TextRole::Label => Some("input"),
            TextRole::Title => Some("title"),
            _ => None,
        };
        if let Some(component) = named {
            return TextStyle::new(
                self.metric(component, "fontSize").px(),
                self.metric(component, "fontWeight").px(),
            )
            .lh(self.metric(component, "lineHeight").px());
        }
        let size = self
            .number(match role {
                TextRole::Small | TextRole::Caption => "font-size-xs",
                TextRole::UiSmall | TextRole::MonoSmall => "font-size-sm",
                TextRole::Heading => "font-size-lg",
                _ => "font-size-base",
            })
            .px();
        let weight = self
            .number(if matches!(role, TextRole::Heading) {
                "font-weight-semibold"
            } else {
                "font-weight-regular"
            })
            .px();
        let line = self
            .number(if matches!(role, TextRole::Heading) {
                "line-height-tight"
            } else {
                "line-height-normal"
            })
            .px();
        let style = TextStyle::new(size, weight).lh(size * line);
        if matches!(role, TextRole::Mono | TextRole::MonoSmall) {
            style.mono()
        } else {
            style
        }
    }
    /// Replaces `style.weight` with a named theme weight token (e.g. `"font-weight-medium"`).
    pub(crate) fn with_weight(&self, mut style: TextStyle, weight_token: &str) -> TextStyle {
        style.weight = self.number(weight_token).px();
        style
    }
    /// `TextStyle` for `role` with its ceiled tight line height (`ceil(size * line-height-tight)`).
    pub(crate) fn text_tight(&self, role: TextRole) -> TextStyle {
        let style = self.text(role);
        style.lh((style.size * self.number("line-height-tight").px()).ceil())
    }
    pub(crate) fn shadow_css(&self, name: &str) -> &'static str {
        self.scoped_value("shadows", name)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("No generated CSS shadow {name}"))
    }
    pub fn shadows(&self, name: &str) -> Vec<rune::Shadow> {
        rune_kit::css::box_shadows(self.shadow_css(name), |color| color)
    }
    pub(crate) fn duration_seconds(&self, role: MotionRole) -> f32 {
        let raw = self.metric_string(
            match role {
                MotionRole::Control => "transition",
                MotionRole::Disclosure => "disclosure",
            },
            "transitionDuration",
        );
        let first = raw.split(',').next().unwrap().trim();
        if let Some(value) = first.strip_suffix("ms") {
            value.parse::<f32>().expect("CSS duration") / 1000.0
        } else {
            first
                .strip_suffix('s')
                .expect("CSS seconds")
                .parse()
                .expect("CSS duration")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_resolve_mode_overrides_and_shared_tokens() {
        let strings = &document()["strings"];
        for dark in [false, true] {
            let t = tokens(dark);
            for section in [t.mode(), "shared"] {
                for key in strings[section].as_object().unwrap().keys() {
                    assert!(!t.string(key).is_empty(), "empty string token {key}");
                }
            }
        }
        assert_eq!(
            tokens(false).string("font-family-sans"),
            tokens(true).string("font-family-sans")
        );
        assert_eq!(
            tokens(false).string("font-family-mono"),
            tokens(true).string("font-family-mono")
        );
        assert_ne!(
            tokens(false).string("surface-canvas"),
            tokens(true).string("surface-canvas")
        );
    }
}
