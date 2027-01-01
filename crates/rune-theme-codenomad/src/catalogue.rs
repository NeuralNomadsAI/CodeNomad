//! Shared UI messages, lazily decoded one locale at a time with Solid's English fallback.
use crate::catalogue_locales::SOURCES;
pub use crate::catalogue_locales::{LANGUAGE_NAMES, SUPPORTED_LOCALES};
use serde_json::Value;
use std::sync::OnceLock;
include!(concat!(env!("OUT_DIR"), "/catalogue_keys.rs"));
thread_local! { static RENDER_LOCALE: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) }; }
pub fn render_locale(default: impl FnOnce() -> &'static str) -> &'static str {
    RENDER_LOCALE.get().unwrap_or_else(default)
}
/// A render-local catalogue selection; deferred builders capture this selection explicitly.
pub fn with_locale<T>(locale: &'static str, render: impl FnOnce() -> T) -> T {
    struct Restore(Option<&'static str>);
    impl Drop for Restore {
        fn drop(&mut self) {
            RENDER_LOCALE.set(self.0);
        }
    }
    let _restore = Restore(RENDER_LOCALE.replace(Some(locale)));
    render()
}

fn matched_index(locale: &str) -> Option<usize> {
    let locale = locale.trim();
    if locale.is_empty() {
        return None;
    }
    SOURCES
        .iter()
        .position(|(tag, _, _)| tag.eq_ignore_ascii_case(locale))
        .or_else(|| {
            let language = locale.split(['-', '_']).next().unwrap_or_default();
            SOURCES.iter().position(|(id, _, _)| {
                id.split('-')
                    .next()
                    .is_some_and(|base| base.eq_ignore_ascii_case(language))
            })
        })
}

fn index(locale: &str) -> usize {
    matched_index(locale).unwrap_or_else(|| {
        SOURCES
            .iter()
            .position(|(tag, _, _)| *tag == "en")
            .expect("English catalogue")
    })
}

pub fn match_locale(locale: &str) -> Option<&'static str> {
    matched_index(locale).map(|i| SOURCES[i].0)
}
fn messages(i: usize) -> &'static [Option<String>] {
    static CATALOGUES: [OnceLock<Vec<Option<String>>>; SOURCES.len()] =
        [const { OnceLock::new() }; SOURCES.len()];
    CATALOGUES[i].get_or_init(|| {
        let json = miniz_oxide::inflate::decompress_to_vec(SOURCES[i].1)
            .expect("compressed generated messages");
        serde_json::from_slice(&json).expect("generated messages")
    })
}
pub fn direction(locale: &str) -> &'static str {
    if SOURCES[index(locale)].2 {
        "rtl"
    } else {
        "ltr"
    }
}
pub fn canonical_locale(locale: &str) -> &'static str {
    SOURCES[index(locale)].0
}
fn rune_overlay(locale: &str, key: &str) -> Option<&'static str> {
    if let Some(value) = panel_messages()
        .get(locale)
        .and_then(|map| map.get(key))
        .or_else(|| panel_messages().get("en").and_then(|map| map.get(key)))
        .and_then(Value::as_str)
    {
        return Some(value);
    }
    if key.starts_with("rune.servers.") {
        static SSH: OnceLock<Value> = OnceLock::new();
        return SSH
            .get_or_init(|| {
                serde_json::from_str(include_str!("../assets/ssh-messages.json"))
                    .expect("SSH messages")
            })
            .get(locale)?
            .get(key)?
            .as_str();
    }
    let fold = match key {
        "filesPanel.fold.line" => Some(0),
        "filesPanel.unfold.line" => Some(1),
        "filesPanel.fold.all" => Some(2),
        "filesPanel.unfold.all" => Some(3),
        _ => None,
    };
    if let Some(i) = fold {
        let labels = match locale {
            "de" => [
                "Zeile {line} einklappen",
                "Zeile {line} ausklappen",
                "Alle einklappen",
                "Alle ausklappen",
            ],
            "es" => [
                "Plegar línea {line}",
                "Desplegar línea {line}",
                "Plegar todo",
                "Desplegar todo",
            ],
            "fr" => [
                "Plier la ligne {line}",
                "Déplier la ligne {line}",
                "Tout plier",
                "Tout déplier",
            ],
            "he" => [
                "כיווץ שורה {line}",
                "הרחבת שורה {line}",
                "כיווץ הכול",
                "הרחבת הכול",
            ],
            "ja" => [
                "{line} 行目を折りたたむ",
                "{line} 行目を展開",
                "すべて折りたたむ",
                "すべて展開",
            ],
            "ne" => [
                "लाइन {line} खुम्च्याउनुहोस्",
                "लाइन {line} फुकाउनुहोस्",
                "सबै खुम्च्याउनुहोस्",
                "सबै फुकाउनुहोस्",
            ],
            "pt-BR" => [
                "Recolher linha {line}",
                "Expandir linha {line}",
                "Recolher tudo",
                "Expandir tudo",
            ],
            "ru" => [
                "Свернуть строку {line}",
                "Развернуть строку {line}",
                "Свернуть всё",
                "Развернуть всё",
            ],
            "tr" => [
                "{line}. satırı katla",
                "{line}. satırı aç",
                "Tümünü katla",
                "Tümünü aç",
            ],
            "zh-Hans" => [
                "折叠第 {line} 行",
                "展开第 {line} 行",
                "全部折叠",
                "全部展开",
            ],
            _ => [
                "Fold line {line}",
                "Unfold line {line}",
                "Fold all",
                "Unfold all",
            ],
        };
        return Some(labels[i]);
    }
    if key != "settings.info.updates.feed.alpha" {
        return None;
    }
    Some(match locale {
        "es" => "Versiones alfa (Rune)",
        "fr" => "Versions alpha (Rune)",
        "ru" => "Альфа-релизы (Rune)",
        "ja" => "アルファ版リリース (Rune)",
        "zh-Hans" => "Alpha 测试版 (Rune)",
        "he" => "גרסאות אלפא (Rune)",
        "de" => "Alpha-Releases (Rune)",
        "ne" => "अल्फा रिलिजहरू (Rune)",
        "pt-BR" => "Versões alfa (Rune)",
        "tr" => "Alfa sürümler (Rune)",
        _ => "Alpha releases (Rune)",
    })
}

fn panel_messages() -> &'static Value {
    static MESSAGES: OnceLock<Value> = OnceLock::new();
    MESSAGES.get_or_init(|| {
        serde_json::from_str(include_str!("../assets/rune-panel-messages.json"))
            .expect("Rune extension messages")
    })
}

pub fn message(locale: &str, key: &str) -> Option<&'static str> {
    let idx = index(locale);
    let slot = KEYS.binary_search(&key).ok();
    slot.and_then(|slot| messages(idx)[slot].as_deref())
        .or_else(|| rune_overlay(SOURCES[idx].0, key))
        .or_else(|| slot.and_then(|slot| messages(index("en"))[slot].as_deref()))
}
/// `{word}` placeholders match the Solid catalogue; absent supplied values become empty text.
pub fn format(locale: &str, key: &str, params: &[(&str, &str)]) -> String {
    let template = message(locale, key).unwrap_or(key);
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        if let Some(end) = rest.find('}') {
            let name = &rest[1..end];
            if !name.is_empty() && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_') {
                out.push_str(
                    params
                        .iter()
                        .find(|(key, _)| *key == name)
                        .map(|(_, value)| *value)
                        .unwrap_or_default(),
                );
                rest = &rest[end + 1..];
                continue;
            }
        }
        out.push('{');
        rest = &rest[1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn packed_catalogues_preserve_values_and_missing_translations() {
        for (i, (locale, _, _)) in SOURCES.iter().enumerate() {
            let path = format!(
                "{}/assets/catalogues/{locale}.json",
                env!("CARGO_MANIFEST_DIR")
            );
            let expected: std::collections::BTreeMap<String, String> =
                serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            let values = messages(i);
            assert_eq!(values.len(), KEYS.len());
            assert_eq!(values.iter().flatten().count(), expected.len());
            for (key, value) in expected {
                assert_eq!(
                    message(locale, &key),
                    Some(value.as_str()),
                    "{locale}: {key}"
                );
            }
        }
    }

    #[test]
    fn shared_catalogues_keep_locale_direction_and_fallback() {
        assert_eq!(SUPPORTED_LOCALES.len(), 11);
        assert_eq!(direction("he"), "rtl");
        assert_eq!(direction("fr"), "ltr");
        assert_eq!(
            message("fr", "interruption.previous"),
            Some("Demande précédente")
        );
        assert_eq!(
            message("ja", "settings.servers.remove.tabs.one"),
            Some("closing {count} open tab")
        );
        assert_eq!(
            message("unknown", "interruption.next"),
            message("en", "interruption.next")
        );
        assert_eq!(
            message("zh-TW", "interruption.next"),
            message("zh-Hans", "interruption.next")
        );
        assert!(message("fr", "not-a-real-key").is_none());
    }

    #[test]
    fn canonical_locale_accepts_platform_tags() {
        assert_eq!(canonical_locale(" zh_HaNS "), "zh-Hans");
        assert_eq!(canonical_locale(" HE_il "), "he");
        assert_eq!(canonical_locale("fr-CA"), "fr");
        assert_eq!(canonical_locale(" PT_br "), "pt-BR");
        assert_eq!(match_locale("pt"), Some("pt-BR"));
        assert_eq!(message("pt-BR", "settings.title"), Some("Configurações"));
        assert_eq!(canonical_locale("xx_YY"), "en");
        assert_eq!(match_locale("zh-TW"), Some("zh-Hans"));
        assert_eq!(match_locale("fr-CA"), Some("fr"));
        assert_eq!(match_locale("xx_YY"), None);
        assert_eq!(match_locale("   "), None);
    }

    #[test]
    fn interpolation_preserves_unrecognized_braces() {
        assert_eq!(
            format("en", "not {a-b} {value}", &[("value", "yes")]),
            "not {a-b} yes"
        );
    }

    #[test]
    fn alpha_feed_label_is_localized_across_all_locales() {
        let en = message("en", "settings.info.updates.feed.alpha").expect("en alpha label");
        assert_eq!(en, "Alpha releases (Rune)");
        for &locale in SUPPORTED_LOCALES {
            let label = message(locale, "settings.info.updates.feed.alpha")
                .expect("alpha feed label for supported locale");
            assert!(!label.is_empty(), "{locale} alpha label must not be empty");
            if locale != "en" {
                assert_ne!(
                    label, en,
                    "{locale} must have a localized alpha feed label instead of English fallback"
                );
            }
        }
    }

    #[test]
    fn panel_script_messages_cover_every_supported_locale() {
        let all = panel_messages();
        let keys = all["en"].as_object().unwrap();
        for &locale in SUPPORTED_LOCALES {
            let translated = all[locale].as_object().unwrap();
            assert_eq!(translated.len(), keys.len(), "{locale}");
            for key in keys.keys() {
                assert!(
                    translated[key]
                        .as_str()
                        .is_some_and(|text| !text.is_empty()),
                    "{locale}: {key}"
                );
                assert_eq!(message(locale, key), translated[key].as_str());
            }
        }
    }

    #[test]
    fn opencode_log_level_options_are_localized_across_all_locales() {
        const KEYS: [&str; 4] = [
            "settings.opencode.logLevel.option.debug",
            "settings.opencode.logLevel.option.info",
            "settings.opencode.logLevel.option.warn",
            "settings.opencode.logLevel.option.error",
        ];
        // Cognates/loanwords that intentionally match English in those locales.
        let allowed_same_as_en = |locale: &str, key: &str| {
            matches!(
                (locale, key),
                ("de", "settings.opencode.logLevel.option.debug")
                    | ("de" | "fr", "settings.opencode.logLevel.option.info")
                    | ("es", "settings.opencode.logLevel.option.error")
            )
        };
        assert_eq!(
            message("es", "settings.opencode.logLevel.option.info"),
            Some("Información")
        );
        assert_eq!(
            message("de", "settings.opencode.logLevel.option.warn"),
            Some("Warnung")
        );
        for &locale in SUPPORTED_LOCALES {
            let mut seen = std::collections::HashSet::new();
            for key in KEYS {
                let en = message("en", key).expect("en log level label");
                let label = message(locale, key).expect("localized log level label");
                assert!(
                    !label.trim().is_empty(),
                    "{locale}: {key} must not be empty"
                );
                assert!(
                    seen.insert(label),
                    "{locale}: duplicate log level label {label:?} for {key}"
                );
                if locale != "en" && !allowed_same_as_en(locale, key) {
                    assert_ne!(label, en, "{locale}: {key} must be localized");
                }
            }
        }
    }
}
