use crate::{State, content::Part, strings::format_locale};

pub(super) fn message_timestamp(
    s: &State,
    m: &crate::Message,
    backend_override: Option<&crate::backend::Backend>,
) -> Option<String> {
    let created_ms = backend_override
        .or_else(|| s.transcript_display.messages.backend())
        .and_then(|backend| backend.message_created(&m.id))
        .or_else(|| {
            m.parts.iter().find_map(|part| match part {
                Part::Tool(tool) => tool.message_created,
                _ => None,
            })
        })?;
    format_message_timestamp(created_ms as f64, format_locale())
}

fn capitalize_agent(agent: &str) -> String {
    let mut chars = agent.chars();
    match chars.next() {
        Some(first) if first.is_ascii_lowercase() => {
            format!("{}{}", first.to_ascii_uppercase(), chars.as_str())
        }
        _ => agent.to_owned(),
    }
}

pub(super) fn message_agent_meta(
    s: &State,
    m: &crate::Message,
    backend_override: Option<&crate::backend::Backend>,
) -> Option<String> {
    if m.role == "user" {
        return None;
    }
    let meta = backend_override
        .or_else(|| s.transcript_display.messages.backend())
        .and_then(|backend| backend.message_meta(&m.id))?;
    let models = s
        .agent
        .as_ref()
        .map(|agent| agent.models.as_slice())
        .unwrap_or(&[]);
    format_agent_meta(&meta, models)
}

fn format_agent_meta(
    meta: &codenomad_client::http::MessageAgentMeta,
    models: &[codenomad_client::agent_api::Model],
) -> Option<String> {
    let mut segments = Vec::with_capacity(3);
    if let Some(agent) = meta.agent.as_deref() {
        segments.push(capitalize_agent(agent));
    }
    if let Some(model_id) = meta.model_id.as_deref() {
        let provider_id = meta.provider_id.as_deref();
        let display_name = models
            .iter()
            .find(|model| {
                model.reference["id"].as_str() == Some(model_id)
                    && (provider_id.is_none()
                        || model.reference["providerID"].as_str() == provider_id)
                    && model
                        .reference
                        .get("variant")
                        .is_none_or(serde_json::Value::is_null)
            })
            .map(|model| {
                model
                    .label
                    .split_once(" · ")
                    .map(|(_, name)| name.to_owned())
                    .unwrap_or_else(|| model.label.clone())
            });
        let base = display_name.unwrap_or_else(|| match provider_id {
            Some(provider) => format!("{provider}/{model_id}"),
            None => model_id.to_owned(),
        });
        segments.push(base);
        if let Some(variant) = meta.variant.as_deref().filter(|v| !v.is_empty()) {
            segments.push(variant.to_owned());
        }
    }
    (!segments.is_empty()).then(|| segments.join(" • "))
}

// Matches Solid's message-item.tsx Date.toLocaleString(locale, { year: "numeric", month: "2-digit",
// day: "2-digit", hour: "2-digit", minute: "2-digit" }).
pub(crate) fn format_message_timestamp(millis: f64, locale: &str) -> Option<String> {
    let millis = (millis != 0.0 && millis.abs() <= 8.64e15).then_some(millis)?;
    format_local_timestamp(millis, locale)
}

#[cfg(target_arch = "wasm32")]
fn format_local_timestamp(millis: f64, locale: &str) -> Option<String> {
    use js_sys::{Array, Intl, Object, Reflect};
    use wasm_bindgen::JsValue;
    let options = Object::new();
    for (key, value) in [
        ("year", "numeric"),
        ("month", "2-digit"),
        ("day", "2-digit"),
        ("hour", "2-digit"),
        ("minute", "2-digit"),
    ] {
        Reflect::set(&options, &key.into(), &value.into()).ok()?;
    }
    let locales = Array::of1(&JsValue::from_str(locale));
    Intl::DateTimeFormat::new(&locales, &options)
        .format()
        .call1(&JsValue::UNDEFINED, &millis.into())
        .ok()?
        .as_string()
}

#[cfg(not(target_arch = "wasm32"))]
fn format_local_timestamp(millis: f64, locale: &str) -> Option<String> {
    let local = codenomad_host_process::local_clock((millis / 1000.0).floor() as i64)?;
    Some(format_civil_timestamp(local, locale))
}

#[cfg(not(target_arch = "wasm32"))]
fn format_civil_timestamp(local: (i32, i32, i32, i32, i32), locale: &str) -> String {
    let (year, month, day, hour, minute) = local;
    let locale = crate::strings::civil_date_locale(locale);
    match locale {
        "en" => format!(
            "{month:02}/{day:02}/{year:04}, {:02}:{minute:02} {}",
            (hour + 11) % 12 + 1,
            if hour < 12 { "AM" } else { "PM" }
        ),
        "es" | "pt-BR" => format!("{day:02}/{month:02}/{year:04}, {hour:02}:{minute:02}"),
        "fr" => format!("{day:02}/{month:02}/{year:04} {hour:02}:{minute:02}"),
        "ru" | "he" | "de" => format!("{day:02}.{month:02}.{year:04}, {hour:02}:{minute:02}"),
        "tr" => format!("{day:02}.{month:02}.{year:04} {hour:02}:{minute:02}"),
        "ja" | "zh-Hans" => format!("{year:04}/{month:02}/{day:02} {hour:02}:{minute:02}"),
        "ne" => format!("{year:04}-{month:02}-{day:02}, {hour:02}:{minute:02}")
            .chars()
            .map(|ch| {
                ch.to_digit(10)
                    .and_then(|digit| char::from_u32('०' as u32 + digit))
                    .unwrap_or(ch)
            })
            .collect(),
        _ => format!("{day:02}/{month:02}/{year:04} {hour:02}:{minute:02}"),
    }
}

#[cfg(test)]
#[test]
fn assistant_agent_meta_formats_agent_model_and_variant() {
    let models = vec![codenomad_client::agent_api::Model {
        reference: serde_json::json!({"providerID": "claude-agent", "id": "fable-5-2"}),
        label: "claude-agent · Fable 5.2".into(),
        included: true,
        limit: None,
    }];
    let meta = codenomad_client::http::MessageAgentMeta {
        agent: Some("build".into()),
        provider_id: Some("claude-agent".into()),
        model_id: Some("fable-5-2".into()),
        variant: Some("high".into()),
    };
    assert_eq!(
        format_agent_meta(&meta, &models).as_deref(),
        Some("Build • Fable 5.2 • high")
    );
    let fallback = codenomad_client::http::MessageAgentMeta {
        agent: Some("plan".into()),
        provider_id: Some("openai".into()),
        model_id: Some("gpt-5".into()),
        variant: None,
    };
    assert_eq!(
        format_agent_meta(&fallback, &models).as_deref(),
        Some("Plan • openai/gpt-5")
    );
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn message_timestamp_matches_solid_intl_in_all_app_locales() {
    let midnight = (2026, 1, 5, 0, 7);
    let morning = (2026, 3, 9, 8, 5);
    let noon = (2026, 6, 15, 12, 0);
    let evening = (2026, 11, 28, 17, 37);
    for (locale, m0, m1, m2, m3) in [
        (
            "en",
            "01/05/2026, 12:07 AM",
            "03/09/2026, 08:05 AM",
            "06/15/2026, 12:00 PM",
            "11/28/2026, 05:37 PM",
        ),
        (
            "es",
            "05/01/2026, 00:07",
            "09/03/2026, 08:05",
            "15/06/2026, 12:00",
            "28/11/2026, 17:37",
        ),
        (
            "pt-BR",
            "05/01/2026, 00:07",
            "09/03/2026, 08:05",
            "15/06/2026, 12:00",
            "28/11/2026, 17:37",
        ),
        (
            "fr",
            "05/01/2026 00:07",
            "09/03/2026 08:05",
            "15/06/2026 12:00",
            "28/11/2026 17:37",
        ),
        (
            "ru",
            "05.01.2026, 00:07",
            "09.03.2026, 08:05",
            "15.06.2026, 12:00",
            "28.11.2026, 17:37",
        ),
        (
            "ja",
            "2026/01/05 00:07",
            "2026/03/09 08:05",
            "2026/06/15 12:00",
            "2026/11/28 17:37",
        ),
        (
            "zh-Hans",
            "2026/01/05 00:07",
            "2026/03/09 08:05",
            "2026/06/15 12:00",
            "2026/11/28 17:37",
        ),
        (
            "he",
            "05.01.2026, 00:07",
            "09.03.2026, 08:05",
            "15.06.2026, 12:00",
            "28.11.2026, 17:37",
        ),
        (
            "de",
            "05.01.2026, 00:07",
            "09.03.2026, 08:05",
            "15.06.2026, 12:00",
            "28.11.2026, 17:37",
        ),
        (
            "tr",
            "05.01.2026 00:07",
            "09.03.2026 08:05",
            "15.06.2026 12:00",
            "28.11.2026 17:37",
        ),
        (
            "ne",
            "२०२६-०१-०५, ००:०७",
            "२०२६-०३-०९, ०८:०५",
            "२०२६-०६-१५, १२:००",
            "२०२६-११-२८, १७:३७",
        ),
    ] {
        assert_eq!(
            format_civil_timestamp(midnight, locale),
            m0,
            "{locale} midnight"
        );
        assert_eq!(
            format_civil_timestamp(morning, locale),
            m1,
            "{locale} morning"
        );
        assert_eq!(format_civil_timestamp(noon, locale), m2, "{locale} noon");
        assert_eq!(
            format_civil_timestamp(evening, locale),
            m3,
            "{locale} evening"
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn message_timestamp_handles_bcp47_tags() {
    let evening = (2026, 11, 28, 17, 37);
    assert_eq!(format_civil_timestamp(evening, "fr-FR"), "28/11/2026 17:37");
    assert_eq!(
        format_civil_timestamp(evening, "de-DE"),
        "28.11.2026, 17:37"
    );
    assert_eq!(
        format_civil_timestamp(evening, "en-US"),
        "11/28/2026, 05:37 PM"
    );
    assert_eq!(format_civil_timestamp(evening, "en-GB"), "28/11/2026 17:37");
    assert_eq!(format_civil_timestamp(evening, "ja-JP"), "2026/11/28 17:37");
    assert_eq!(format_civil_timestamp(evening, "zh-CN"), "2026/11/28 17:37");
}
