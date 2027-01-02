//! Shared UI catalogue access. Locale override supports isolated fixtures and saved web choice.
#[cfg(target_arch = "wasm32")]
const LOCAL_STORAGE_KEY: &str = "codenomad.locale";

#[cfg(not(target_arch = "wasm32"))]
fn detect_system_locale_tag() -> String {
    let raw = std::env::var("RUNE_LOCALE")
        .ok()
        .or_else(sys_locale::get_locale)
        .unwrap_or_else(|| "en".into());
    normalize_bcp47_tag(&raw)
}

#[cfg(target_arch = "wasm32")]
fn detect_system_locale_tag() -> String {
    if let Some(window) = web_sys::window() {
        let languages = window.navigator().languages();
        for i in 0..languages.length() {
            if let Some(tag) = languages.get(i).as_string() {
                let normalized = normalize_bcp47_tag(&tag);
                if normalized != "en" || tag.trim().to_ascii_lowercase().starts_with("en") {
                    return normalized;
                }
            }
        }
        if let Some(tag) = window.navigator().language() {
            return normalize_bcp47_tag(&tag);
        }
    }
    "en".into()
}

fn normalize_bcp47_tag(raw: &str) -> String {
    let base = raw.trim().split(['.', '@']).next().unwrap_or_default();
    let tag = base.replace('_', "-");
    let valid = !tag.is_empty()
        && !tag.eq_ignore_ascii_case("C")
        && !tag.eq_ignore_ascii_case("POSIX")
        && tag
            .split('-')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric()));
    if valid { tag } else { "en".into() }
}

/// The OS or browser regional locale tag, ignoring any saved UI language override.
pub fn system_locale_tag() -> &'static str {
    static SYSTEM_TAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    SYSTEM_TAG.get_or_init(detect_system_locale_tag).as_str()
}

/// The app catalogue locale matching [`system_locale_tag`].
pub fn system_locale() -> &'static str {
    rune_theme_codenomad::catalogue::canonical_locale(system_locale_tag())
}

std::thread_local! {
    static RENDER_FORMAT_LOCALE: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

/// Active regional format locale override, if different from the UI catalogue locale.
pub fn format_locale_override() -> Option<&'static str> {
    RENDER_FORMAT_LOCALE.get()
}

/// Active locale for numeric dates, times, numbers and currency.
pub fn format_locale() -> &'static str {
    RENDER_FORMAT_LOCALE.get().unwrap_or_else(locale)
}

/// Scope regional date, time and number formatting without changing the UI catalogue locale.
pub fn with_format_locale<T>(locale: Option<&'static str>, render: impl FnOnce() -> T) -> T {
    struct Restore(Option<&'static str>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RENDER_FORMAT_LOCALE.set(self.0);
        }
    }
    let _restore = Restore(RENDER_FORMAT_LOCALE.replace(locale));
    render()
}

/// Scope both the UI catalogue locale and an optional regional format locale override.
pub fn with_locales<T>(
    ui_locale: &'static str,
    format_override: Option<&'static str>,
    render: impl FnOnce() -> T,
) -> T {
    with_locale(ui_locale, || with_format_locale(format_override, render))
}

/// Map a BCP-47 tag to the table key used by civil date formatters.
/// Non-US English tags return `""` so callers fall back to 24-hour DMY instead of US MDY.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub(crate) fn civil_date_locale(locale: &str) -> &str {
    let mut parts = locale.trim().split(['-', '_']);
    let lang = parts.next().unwrap_or_default();
    let second = parts.next();
    if lang.eq_ignore_ascii_case("en") {
        return match second {
            None => "en",
            Some(region)
                if region.eq_ignore_ascii_case("US") || region.eq_ignore_ascii_case("PH") =>
            {
                "en"
            }
            _ => "",
        };
    }
    match lang.to_ascii_lowercase().as_str() {
        "de" => "de",
        "es" => "es",
        "fr" => "fr",
        "he" | "iw" => "he",
        "ja" => "ja",
        "ne" => "ne",
        "pt" => "pt-BR",
        "ru" => "ru",
        "tr" => "tr",
        "zh" => "zh-Hans",
        _ => "",
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_bcp47_and_posix_tags() {
        assert_eq!(normalize_bcp47_tag("fr_FR.UTF-8"), "fr-FR");
        assert_eq!(normalize_bcp47_tag("de_DE.UTF-8@euro"), "de-DE");
        assert_eq!(normalize_bcp47_tag(" en-GB "), "en-GB");
        assert_eq!(normalize_bcp47_tag("C.UTF-8"), "en");
        assert_eq!(normalize_bcp47_tag("POSIX"), "en");
        assert_eq!(normalize_bcp47_tag(""), "en");
        assert_eq!(normalize_bcp47_tag("fr--FR"), "en");
        assert_eq!(normalize_bcp47_tag("fr/FR"), "en");
    }

    #[test]
    fn civil_date_locale_distinguishes_us_english_and_bcp47_tags() {
        assert_eq!(civil_date_locale("en"), "en");
        assert_eq!(civil_date_locale("en-US"), "en");
        assert_eq!(civil_date_locale("en_PH"), "en");
        assert_eq!(civil_date_locale("en-GB"), "");
        assert_eq!(civil_date_locale("en-AU"), "");
        assert_eq!(civil_date_locale("fr-FR"), "fr");
        assert_eq!(civil_date_locale("de_DE"), "de");
        assert_eq!(civil_date_locale("pt-PT"), "pt-BR");
        assert_eq!(civil_date_locale("zh-CN"), "zh-Hans");
        assert_eq!(civil_date_locale("iw-IL"), "he");
        assert_eq!(civil_date_locale("nl-NL"), "");
    }

    #[test]
    fn with_locales_scopes_format_locale_independently() {
        with_locale("en", || {
            assert_eq!(locale(), "en");
            assert_eq!(format_locale(), "en");
            with_locales("en", Some("fr-FR"), || {
                assert_eq!(locale(), "en");
                assert_eq!(format_locale(), "fr-FR");
            });
            assert_eq!(format_locale(), "en");
        });
    }
}
