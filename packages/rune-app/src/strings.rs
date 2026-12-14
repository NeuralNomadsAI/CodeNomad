//! Shared UI catalogue access. Locale override supports isolated fixtures.
#[cfg(not(target_arch = "wasm32"))]
pub fn system_locale() -> String {
    std::env::var("RUNE_LOCALE")
        .ok()
        .or_else(sys_locale::get_locale)
        .unwrap_or_else(|| "en".into())
}
#[cfg(target_arch = "wasm32")]
pub fn system_locale() -> String {
    web_sys::window()
        .and_then(|w| w.location().search().ok())
        .and_then(|query| web_sys::UrlSearchParams::new_with_str(&query).ok())
        .and_then(|query| query.get("locale"))
        .unwrap_or_else(|| "fr".into())
}

pub fn locale() -> &'static str {
    static LOCALE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    rune_theme_codenomad::catalogue::render_locale(|| {
        LOCALE.get_or_init(|| rune_theme_codenomad::catalogue::canonical_locale(&system_locale()))
    })
}
/// Scope a render and its text to an explicit locale without process-global environment changes.
pub fn with_locale<T>(locale: &'static str, render: impl FnOnce() -> T) -> T {
    rune_theme_codenomad::catalogue::with_locale(locale, render)
}
pub fn t(key: &str) -> &'static str {
    let locale = locale();
    rune_theme_codenomad::catalogue::message(locale, key).expect("shared catalogue key")
}
