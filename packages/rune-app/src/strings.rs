//! Shared UI catalogue access. Locale override supports isolated fixtures and saved web choice.
#[cfg(target_arch = "wasm32")]
const LOCAL_STORAGE_KEY: &str = "codenomad.locale";

#[cfg(not(target_arch = "wasm32"))]
fn detect_initial_locale() -> &'static str {
    let raw = std::env::var("RUNE_LOCALE")
        .ok()
        .or_else(sys_locale::get_locale)
        .unwrap_or_else(|| "en".into());
    rune_theme_codenomad::catalogue::canonical_locale(&raw)
}

#[cfg(target_arch = "wasm32")]
fn detect_initial_locale() -> &'static str {
    if let Some(window) = web_sys::window() {
        if let Some(query) = window
            .location()
            .search()
            .ok()
            .and_then(|search| web_sys::UrlSearchParams::new_with_str(&search).ok())
            .and_then(|params| params.get("locale"))
            .and_then(|raw| rune_theme_codenomad::catalogue::match_locale(&raw))
        {
            return query;
        }
        if let Some(saved) = window
            .local_storage()
            .ok()
            .flatten()
            .and_then(|storage| storage.get_item(LOCAL_STORAGE_KEY).ok().flatten())
            .and_then(|raw| rune_theme_codenomad::catalogue::match_locale(&raw))
        {
            return saved;
        }
        let languages = window.navigator().languages();
        for i in 0..languages.length() {
            if let Some(tag) = languages.get(i).as_string()
                && let Some(matched) = rune_theme_codenomad::catalogue::match_locale(&tag)
            {
                return matched;
            }
        }
        if let Some(tag) = window.navigator().language()
            && let Some(matched) = rune_theme_codenomad::catalogue::match_locale(&tag)
        {
            return matched;
        }
    }
    "en"
}

pub fn remember_web_locale(locale: &'static str) {
    #[cfg(target_arch = "wasm32")]
    {
        let canonical = rune_theme_codenomad::catalogue::canonical_locale(locale);
        if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = storage.set_item(LOCAL_STORAGE_KEY, canonical);
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    let _ = locale;
}

pub fn locale() -> &'static str {
    static LOCALE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    rune_theme_codenomad::catalogue::render_locale(|| LOCALE.get_or_init(detect_initial_locale))
}

/// Brazilian Portuguese has an app catalogue but no published help edition yet.
pub(crate) fn help_url(locale: &str, page: &str) -> String {
    let language = if locale == "pt-BR" { "en" } else { locale };
    format!("https://codenomad.neuralnomadsai.org/{language}/{page}")
}

/// Scope a render and its text to an explicit locale without process-global environment changes.
pub fn with_locale<T>(locale: &'static str, render: impl FnOnce() -> T) -> T {
    rune_theme_codenomad::catalogue::with_locale(locale, render)
}
pub fn t(key: &str) -> &'static str {
    let locale = locale();
    rune_theme_codenomad::catalogue::message(locale, key).expect("shared catalogue key")
}

/// The name of a Mission role; an unknown one keeps its identifier.
pub(crate) fn role_label(role: &str) -> std::borrow::Cow<'static, str> {
    if role.is_empty() {
        return std::borrow::Cow::Borrowed("");
    }
    let key = format!("missions.control.profiles.role.{role}");
    match rune_theme_codenomad::catalogue::message(locale(), &key) {
        Some(label) => std::borrow::Cow::Borrowed(label),
        None => std::borrow::Cow::Owned(role.to_owned()),
    }
}
