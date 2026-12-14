//! Generated CodeNomad design tokens and shared UI messages for the native application.
#![forbid(unsafe_code)]
pub mod action_menu;
#[cfg(feature = "test-support")]
pub mod action_menu_scene;
pub mod ansi;
pub mod attachment;
#[cfg(not(target_arch = "wasm32"))]
pub mod automation;
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub mod automation_scene;
pub mod button;
pub mod card;
pub mod catalogue;
mod catalogue_locales;
pub mod chip;
pub mod clipboard;
pub mod composer;
pub(crate) mod disclosure;
pub mod document_reader;
pub mod empty_state;
pub(crate) mod favorite_star;
pub mod feedback;
pub mod file_row_actions;
pub mod floating_window;
pub mod form_controls;
mod generated_layout;
pub mod git_diff;
pub mod git_panel;
pub mod icon_button;
pub mod icons;
pub mod info_trigger;
pub mod interruption;
mod kit;
pub mod launcher;
pub mod layout;
pub(crate) mod list_row;
pub mod live_voice;
pub mod loading;
pub mod markdown;
mod markdown_math;
pub mod missions;
pub mod output_window;
pub mod palettes;
pub mod panel_script;
pub(crate) mod primitives;
pub mod provider_usage;
pub mod question_receipt;
pub mod search_field;
pub mod section_header;
pub(crate) mod segmented;
pub mod select;
pub mod selection_controls;
pub mod settings;
pub mod shell;
pub mod shell_output;
pub mod status_dot;
pub mod status_panel;
pub mod tabs;
pub(crate) mod theme_context;
pub mod timeline;
pub mod toggle_sweep;
mod tokens;
pub mod tool_card;
pub mod transcript;
pub mod usage;
pub mod web_preview;
pub mod window_control;
pub mod window_frame;
pub mod workspace_tree;
pub use kit::{KitRef, field_kit, kit};
use rune::Theme;
use serde_json::Value;
use std::{ops::Deref, rc::Rc, sync::OnceLock};
pub use tokens::{Dimension, Length, MotionRole, Space, TextRole, Tokens, tokens};

pub(crate) enum ThemeRef {
    Static(&'static Theme),
    Dynamic(Rc<palettes::CustomPalette>),
}

impl Deref for ThemeRef {
    type Target = Theme;
    fn deref(&self) -> &Theme {
        match self {
            Self::Static(theme) => theme,
            Self::Dynamic(palette) => palette.theme(),
        }
    }
}

const THEME: &str = include_str!("../assets/theme.json");
fn document() -> &'static Value {
    static DOCUMENT: OnceLock<Value> = OnceLock::new();
    DOCUMENT.get_or_init(|| serde_json::from_str(THEME).expect("generated CodeNomad theme"))
}
pub(crate) fn theme(dark: bool) -> ThemeRef {
    if let Some(palette) = palettes::active(dark) {
        return match palette {
            palettes::ResolvedPalette::BuiltIn(palette) => ThemeRef::Static(palette.theme()),
            palettes::ResolvedPalette::Custom(palette) => ThemeRef::Dynamic(palette),
        };
    }
    static THEMES: [OnceLock<Theme>; 4] = [const { OnceLock::new() }; 4];
    ThemeRef::Static(THEMES[palette_index(dark)].get_or_init(|| {
        let doc = document();
        if layout::source_palette() {
            let product = serde_json::json!({
                "blend": doc["blend"],
                "name": doc["name"],
                "light": doc["product"]["light"]["colors"],
                "dark": doc["product"]["dark"]["colors"],
            });
            Theme::from_value(&product, dark)
        } else {
            Theme::from_value(doc, dark)
        }
        .expect("generated CodeNomad colors")
    }))
}
fn palette_index(dark: bool) -> usize {
    2 * usize::from(layout::source_palette()) + usize::from(dark)
}

#[cfg(test)]
mod mobile_a11y_tests;
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn both_appearances_resolve_all_shared_tokens() {
        for dark in [false, true] {
            let tokens = tokens(dark);
            for name in document()[if dark { "dark" } else { "light" }]
                .as_object()
                .unwrap()
                .keys()
            {
                let _ = tokens.color(name);
            }
            let kit = kit(dark);
            assert_eq!(kit.dark, dark);
        }
        assert_ne!(
            tokens(false).color("surface-field"),
            tokens(true).color("surface-field")
        );
    }

    #[test]
    fn both_appearances_resolve_shared_numbers_metrics_and_shadows() {
        let doc = document();
        assert!(doc.get("gaps").is_none(), "unexpected top-level gaps");
        assert!(doc.get("layout").is_none(), "unexpected top-level layout");
        for mode in ["light", "dark"] {
            assert!(
                doc["product"][mode].get("shadows").is_none(),
                "unexpected product.{mode}.shadows"
            );
        }

        let shared_numbers = doc["numbers"]["shared"]
            .as_object()
            .expect("numbers.shared object");
        assert!(!shared_numbers.is_empty());
        let shared_metrics = doc["metrics"]["shared"]
            .as_object()
            .expect("metrics.shared object");
        assert!(!shared_metrics.is_empty());

        for dark in [false, true] {
            let t = tokens(dark);
            for name in shared_numbers.keys() {
                assert!(t.number(name).px().is_finite(), "non-finite number {name}");
            }
            for (component, group) in shared_metrics {
                for (property, value) in group.as_object().expect("metric group object") {
                    if value.is_string() {
                        assert!(
                            !t.metric_string(component, property).is_empty(),
                            "empty metric string {component}.{property}"
                        );
                    } else {
                        assert!(
                            t.metric(component, property).px().is_finite(),
                            "non-finite metric {component}.{property}"
                        );
                    }
                }
            }
            let shadows = doc["shadows"][t.mode()]
                .as_object()
                .expect("mode shadows object");
            assert!(!shadows.is_empty());
            for name in shadows.keys() {
                assert!(!t.shadow_css(name).is_empty(), "empty shadow {name}");
                assert!(!t.shadows(name).is_empty(), "unparsed shadow {name}");
            }
        }
    }
}
