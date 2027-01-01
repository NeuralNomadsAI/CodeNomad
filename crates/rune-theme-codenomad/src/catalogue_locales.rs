// Supported locales, their names and packed catalogues (`assets/catalogues/<locale>.json`,
// compressed by `build.rs`). A new locale also needs its entry in `assets/catalogues.json`.
#[rustfmt::skip]
pub const SUPPORTED_LOCALES: &[&str] = &[
    "en", "es", "fr", "ru", "ja", "zh-Hans", "he", "de", "ne", "tr", "pt-BR",
];
#[rustfmt::skip]
pub const LANGUAGE_NAMES: &[(&str, &str)] = &[
    ("en", "English"),
    ("es", "Español"),
    ("fr", "Français"),
    ("ru", "Русский"),
    ("ja", "日本語"),
    ("zh-Hans", "简体中文"),
    ("he", "עברית"),
    ("de", "Deutsch"),
    ("ne", "नेपाली"),
    ("tr", "Türkçe"),
    ("pt-BR", "Português (Brasil)"),
];
#[rustfmt::skip]
pub(super) const SOURCES: &[(&str, &[u8], bool)] = &[
    ("en", include_bytes!(concat!(env!("OUT_DIR"), "/en.deflate")), false),
    ("es", include_bytes!(concat!(env!("OUT_DIR"), "/es.deflate")), false),
    ("fr", include_bytes!(concat!(env!("OUT_DIR"), "/fr.deflate")), false),
    ("ru", include_bytes!(concat!(env!("OUT_DIR"), "/ru.deflate")), false),
    ("ja", include_bytes!(concat!(env!("OUT_DIR"), "/ja.deflate")), false),
    ("zh-Hans", include_bytes!(concat!(env!("OUT_DIR"), "/zh-Hans.deflate")), false),
    ("he", include_bytes!(concat!(env!("OUT_DIR"), "/he.deflate")), true),
    ("de", include_bytes!(concat!(env!("OUT_DIR"), "/de.deflate")), false),
    ("ne", include_bytes!(concat!(env!("OUT_DIR"), "/ne.deflate")), false),
    ("tr", include_bytes!(concat!(env!("OUT_DIR"), "/tr.deflate")), false),
    ("pt-BR", include_bytes!(concat!(env!("OUT_DIR"), "/pt-BR.deflate")), false),
];
