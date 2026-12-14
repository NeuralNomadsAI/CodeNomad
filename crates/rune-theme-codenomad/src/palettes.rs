//! Built-in and runtime-derived custom palettes resolved by the same Solid CSS pipeline.
mod derive;
pub(crate) use derive::mix_oklab_color;
pub use derive::{
    ColorField, ColorSchemeColors, format_hex, high_contrast_colors, is_canonical_hex, luminance,
    normalize_hex, parse_rgb,
};

use rune::Theme;
use rune_kit::Kit;
use serde_json::Value;
use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::Rc,
    sync::OnceLock,
};

pub struct Palette {
    pub id: &'static str,
    pub label: &'static str,
    pub dark: bool,
    high_contrast: bool,
    source: &'static Value,
    theme: OnceLock<Theme>,
    pub(crate) kit: OnceLock<Box<Kit>>,
    pub(crate) field: OnceLock<Box<Kit>>,
    pub(crate) code: OnceLock<Box<Kit>>,
}

pub(super) fn base_tokens(dark: bool) -> &'static serde_json::Map<String, Value> {
    crate::document()[if dark { "dark" } else { "light" }]
        .as_object()
        .expect("base theme tokens")
}

fn product_shadow(dark: bool, name: &str) -> &'static str {
    let mode = if dark { "dark" } else { "light" };
    crate::document()["product"][mode]["shadows"][name]
        .as_str()
        .expect("generated palette shadow")
}

impl Palette {
    /// The palette's 13 canonical base input colors (before high-contrast stretching).
    pub fn colors(&self) -> ColorSchemeColors {
        ColorSchemeColors::from_token_map(&self.source["colors"])
            .expect("generated palette base colors")
    }

    pub(crate) fn is_high_contrast(&self) -> bool {
        self.high_contrast
    }

    pub(crate) fn theme(&self) -> &Theme {
        self.theme.get_or_init(|| {
            let mode = if self.dark { "dark" } else { "light" };
            let derived = derive::derive_palette_colors(
                Some(self.id),
                self.dark,
                self.high_contrast,
                &self.colors(),
                base_tokens(self.dark),
            );
            let document = serde_json::json!({
                "name": self.id,
                "blend": crate::document()["blend"],
                (mode): derived,
            });
            Theme::from_value(&document, self.dark).expect("derived palette tokens")
        })
    }

    pub(crate) fn shadow(&self, name: &str) -> &'static str {
        product_shadow(self.dark, name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PaletteKey {
    BuiltIn(&'static str, bool),
    Custom(u64),
}

pub struct CustomPalette {
    id: String,
    dark: bool,
    generation: u64,
    theme: Theme,
    kit: OnceCell<Box<Kit>>,
    field: OnceCell<Box<Kit>>,
    code: OnceCell<Box<Kit>>,
}

impl CustomPalette {
    fn new(id: Option<&str>, dark: bool, high_contrast: bool, colors: &ColorSchemeColors) -> Self {
        thread_local! {
            static NEXT_GENERATION: Cell<u64> = const { Cell::new(1) };
        }
        let generation = NEXT_GENERATION.with(|next| {
            let current = next.get();
            next.set(current.wrapping_add(1).max(1));
            current
        });
        let derived =
            derive::derive_palette_colors(id, dark, high_contrast, colors, base_tokens(dark));
        let mode = if dark { "dark" } else { "light" };
        let name = id.unwrap_or("custom").to_owned();
        let document = serde_json::json!({
            "name": name,
            "blend": crate::document()["blend"],
            (mode): derived,
        });
        let theme = Theme::from_value(&document, dark).expect("derived custom palette tokens");
        Self {
            id: name,
            dark,
            generation,
            theme,
            kit: OnceCell::new(),
            field: OnceCell::new(),
            code: OnceCell::new(),
        }
    }

    pub(crate) fn theme(&self) -> &Theme {
        &self.theme
    }

    pub(crate) fn kit(&self) -> &Kit {
        self.kit.get_or_init(|| {
            crate::kit::build_from(self.dark, &|name| self.theme.color(name), &|name| {
                product_shadow(self.dark, name)
            })
        })
    }

    pub(crate) fn field_kit(&self) -> &Kit {
        self.field
            .get_or_init(|| crate::kit::build_field_kit(self.kit()))
    }

    pub(crate) fn code_kit(&self) -> &Kit {
        self.code.get_or_init(|| {
            crate::document_reader::editor::build_code_kit(
                self.dark,
                self.kit(),
                self.theme.color("surface-inset"),
            )
        })
    }

    pub(crate) fn shadow(&self, name: &str) -> &'static str {
        product_shadow(self.dark, name)
    }
}

#[derive(Clone)]
pub enum ResolvedPalette {
    BuiltIn(&'static Palette),
    Custom(Rc<CustomPalette>),
}

impl ResolvedPalette {
    pub fn id(&self) -> &str {
        match self {
            Self::BuiltIn(palette) => palette.id,
            Self::Custom(palette) => &palette.id,
        }
    }

    pub fn dark(&self) -> bool {
        match self {
            Self::BuiltIn(palette) => palette.dark,
            Self::Custom(palette) => palette.dark,
        }
    }

    pub(crate) fn cache_key(&self) -> PaletteKey {
        match self {
            Self::BuiltIn(palette) => PaletteKey::BuiltIn(palette.id, palette.is_high_contrast()),
            Self::Custom(palette) => PaletteKey::Custom(palette.generation),
        }
    }

    pub(crate) fn shadow(&self, name: &str) -> &'static str {
        match self {
            Self::BuiltIn(palette) => palette.shadow(name),
            Self::Custom(palette) => palette.shadow(name),
        }
    }
}

impl From<&'static Palette> for ResolvedPalette {
    fn from(palette: &'static Palette) -> Self {
        Self::BuiltIn(palette)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct CustomCacheKey {
    id: Option<String>,
    dark: bool,
    high_contrast: bool,
    colors: ColorSchemeColors,
}

const CUSTOM_CACHE_LIMIT: usize = 8;

/// Resolves a custom or overridden 13-color palette, caching recent derived instances
/// per thread so repeated frames reuse the built `Theme` and `Kit` without leaking.
pub fn custom(
    id: Option<&str>,
    dark: bool,
    high_contrast: bool,
    colors: ColorSchemeColors,
) -> ResolvedPalette {
    thread_local! {
        static CACHE: RefCell<Vec<(CustomCacheKey, Rc<CustomPalette>)>> = const { RefCell::new(Vec::new()) };
    }
    let key = CustomCacheKey {
        id: id.map(str::to_owned),
        dark,
        high_contrast,
        colors,
    };
    CACHE.with(|cache| {
        let mut entries = cache.borrow_mut();
        if let Some(pos) = entries.iter().position(|(k, _)| k == &key) {
            let entry = entries.remove(pos);
            let resolved = Rc::clone(&entry.1);
            entries.push(entry);
            return ResolvedPalette::Custom(resolved);
        }
        let palette = Rc::new(CustomPalette::new(
            key.id.as_deref(),
            dark,
            high_contrast,
            &key.colors,
        ));
        if entries.len() >= CUSTOM_CACHE_LIMIT {
            entries.remove(0);
        }
        entries.push((key, Rc::clone(&palette)));
        ResolvedPalette::Custom(palette)
    })
}

pub fn built_in() -> &'static [Palette] {
    variants(false)
}

pub fn increased_contrast(palette: Option<&Palette>, dark: bool) -> Option<&'static Palette> {
    let id = palette.map_or(if dark { "classic" } else { "light" }, |palette| palette.id);
    variants(true)
        .iter()
        .find(|variant| variant.id == id && variant.dark == dark)
}

fn variants(high_contrast: bool) -> &'static [Palette] {
    static SOURCE: OnceLock<Vec<Value>> = OnceLock::new();
    static PALETTES: OnceLock<Vec<Palette>> = OnceLock::new();
    static CONTRAST: OnceLock<Vec<Palette>> = OnceLock::new();
    let cache = if high_contrast { &CONTRAST } else { &PALETTES };
    cache.get_or_init(|| {
        SOURCE
            .get_or_init(|| {
                serde_json::from_str(include_str!("../assets/palettes.json"))
                    .expect("generated palettes")
            })
            .iter()
            .map(|source| Palette {
                id: source["id"].as_str().expect("generated palette ID"),
                label: source["labelKey"]
                    .as_str()
                    .expect("generated palette label"),
                dark: source["appearance"] == "dark",
                high_contrast,
                source,
                theme: OnceLock::new(),
                kit: OnceLock::new(),
                field: OnceLock::new(),
                code: OnceLock::new(),
            })
            .collect()
    })
}

#[cfg(test)]
#[test]
fn both_palette_variants_cover_the_source_colours() {
    for palette in variants(false).iter().chain(variants(true)) {
        let mode = if palette.dark { "dark" } else { "light" };
        let derived = derive::derive_palette_colors(
            Some(palette.id),
            palette.dark,
            palette.high_contrast,
            &palette.colors(),
            base_tokens(palette.dark),
        );
        for key in crate::document()["product"][mode]["colors"]
            .as_object()
            .unwrap()
            .keys()
        {
            assert!(derived[key].is_string(), "{} is missing {key}", palette.id);
        }
        let _ = palette.theme();
    }
}

pub(crate) fn active(dark: bool) -> Option<ResolvedPalette> {
    current().filter(|palette| palette.dark() == dark)
}

pub(crate) fn current() -> Option<ResolvedPalette> {
    crate::theme_context::current_palette()
}

pub fn with_resolved<T>(palette: Option<ResolvedPalette>, render: impl FnOnce() -> T) -> T {
    crate::theme_context::with_palette(palette, render)
}

pub fn with_palette<T>(palette: Option<&'static Palette>, render: impl FnOnce() -> T) -> T {
    with_resolved(palette.map(ResolvedPalette::BuiltIn), render)
}
