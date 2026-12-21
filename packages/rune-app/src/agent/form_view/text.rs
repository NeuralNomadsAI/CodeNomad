use crate::{
    State,
    agent_api::Form,
    agent_forms,
    strings::{locale, t},
};
use rune::El;
use rune_theme_codenomad::{catalogue, form_controls};
use std::rc::Rc;

fn format_bound(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

fn format_limit(limit: &str) -> String {
    catalogue::format(
        locale(),
        "toolCall.renderer.read.detail.limit",
        &[("limit", limit)],
    )
}

fn format_items_limit(prefix: &str, count: u64) -> String {
    let count_str = count.to_string();
    let item_key = if count == 1 {
        "newTab.items.one"
    } else {
        "newTab.items.other"
    };
    let items = catalogue::format(locale(), item_key, &[("count", &count_str)]);
    format_limit(&format!("{prefix} {items}"))
}

pub(super) fn validation_message(err: &agent_forms::ValidationError) -> String {
    match err {
        agent_forms::ValidationError::Unsupported => t("rune.unsupported_question").to_string(),
        agent_forms::ValidationError::Required => t("formRequest.errors.validation").to_string(),
        agent_forms::ValidationError::SelectDeclaredOption => {
            t("formRequest.selectPlaceholder").to_string()
        }
        agent_forms::ValidationError::TooShort { min } => format_limit(&format!("≥ {min}")),
        agent_forms::ValidationError::TooLong { max } => format_limit(&format!("≤ {max}")),
        agent_forms::ValidationError::BelowMin { min } => {
            format_limit(&format!("≥ {}", format_bound(*min)))
        }
        agent_forms::ValidationError::AboveMax { max } => {
            format_limit(&format!("≤ {}", format_bound(*max)))
        }
        agent_forms::ValidationError::TooFewItems { min } => format_items_limit("≥", *min),
        agent_forms::ValidationError::TooManyItems { max } => format_items_limit("≤", *max),
        agent_forms::ValidationError::NotNumber
        | agent_forms::ValidationError::NotInteger
        | agent_forms::ValidationError::InvalidFormat => {
            t("toolCall.renderer.toolName.invalid").to_string()
        }
    }
}

pub(super) fn join_notes(parts: &[Option<&str>]) -> Option<String> {
    let joined: Vec<&str> = parts
        .iter()
        .flatten()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    (!joined.is_empty()).then(|| joined.join(" · "))
}

pub(super) fn bounded_note(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{prefix}…")
    } else {
        prefix
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn bounded_option_description(
    scope: &Rc<()>,
    identity: &(String, String),
    field_key: &str,
    option_value: &str,
    option_label: &str,
    raw_description: Option<&str>,
    reveals: usize,
    locked: bool,
    include_option_label: bool,
) -> (Option<String>, Option<El>) {
    let Some(raw) = raw_description else {
        return (None, None);
    };
    let (shown, hidden, next_step) = form_controls::option_description_window(raw, reveals);
    let button = (hidden > 0).then(|| {
        let loc = locale();
        let hidden_str = hidden.to_string();
        let status = catalogue::format(
            loc,
            if hidden == 1 {
                "messageBlock.hiddenText.one"
            } else {
                "messageBlock.hiddenText.other"
            },
            &[("count", &hidden_str)],
        );
        let reveal_text = if next_step == hidden {
            t("messageBlock.hiddenText.showAll").to_string()
        } else {
            let more_str = next_step.to_string();
            catalogue::format(
                loc,
                "messageBlock.hiddenText.showMore",
                &[("count", &more_str)],
            )
        };
        let short_label = bounded_note(option_label, 48);
        let visible_label = if include_option_label {
            format!("{short_label} · {reveal_text}")
        } else {
            reveal_text.clone()
        };
        let reveal_accessible = format!("{short_label} · {reveal_text} · {status}");
        let rid = identity.clone();
        let rval = option_value.to_string();
        form_controls::clear_choice_button(
            &agent_forms::option_desc_reveal_key(field_key, &rval),
            &visible_label,
            &reveal_accessible,
            locked,
            crate::screen::action_tx(scope, move |s: &mut State, _tx| {
                if let Some(a) = s.agent.as_mut().filter(|a| !a.forms_mutating()) {
                    a.note_question_interaction(&rid.0);
                    if let Some(d) = a.drafts.get_mut(&rid) {
                        d.reveal_option_description(&rval);
                    }
                }
            }),
        )
    });
    (Some(shown), button)
}

pub(super) fn field_title(field: &serde_json::Value) -> Option<&str> {
    field["title"]
        .as_str()
        .map(str::trim)
        .filter(|title| !title.is_empty())
}

pub(super) fn field_description(field: &serde_json::Value) -> Option<&str> {
    field["description"]
        .as_str()
        .map(str::trim)
        .filter(|desc| !desc.is_empty())
}

pub(super) fn raw_field_description(field: &serde_json::Value) -> Option<&str> {
    field["description"]
        .as_str()
        .filter(|desc| !desc.trim().is_empty())
}

fn is_websearch_provider_form(form: &Form) -> bool {
    if !form.infer_websearch || form.fields.len() != 1 {
        return false;
    }
    let field = &form.fields[0];
    if field["type"] != "string"
        || field["custom"] == true
        || field["hidden"] == true
        || field["required"] != true
    {
        return false;
    }
    let Some(options) = field["options"].as_array().filter(|opts| !opts.is_empty()) else {
        return false;
    };
    match field["key"].as_str() {
        Some("provider") => true,
        Some("choice") => {
            options.len() == 3
                && ["allow", "choose", "disable"]
                    .iter()
                    .all(|val| options.iter().any(|o| o["value"] == *val))
        }
        _ => false,
    }
}

pub(super) fn form_display_title(form: &Form) -> &str {
    if is_websearch_provider_form(form) {
        t("toolCall.websearch.provider")
    } else {
        form.title.as_str()
    }
}

pub(super) fn is_generic_question_title(title: &str) -> bool {
    let trimmed = title.trim();
    trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("question")
        || trimmed.eq_ignore_ascii_case("questions")
        || trimmed.eq_ignore_ascii_case(t("permissionApproval.kind.question"))
        || trimmed.eq_ignore_ascii_case(t("toolCall.question.title.questions"))
}

pub(super) fn field_caption(
    field: &serde_json::Value,
    display_title: &str,
    visible_count: usize,
    untitled_count: usize,
    untitled_ordinal: usize,
) -> (String, bool) {
    if let Some(title) = field_title(field) {
        return (title.to_string(), true);
    }
    let form_title = display_title.trim();
    if visible_count == 1 && !form_title.is_empty() {
        return (form_title.to_string(), false);
    }
    if untitled_count > 1 {
        return (
            format!("{} {untitled_ordinal}", t("question-receipt.answer")),
            true,
        );
    }
    (t("question-receipt.answer").to_string(), true)
}

pub(super) fn option_label(option: agent_forms::NormalizedOption<'_>, index: usize) -> String {
    option
        .label
        .map(str::to_string)
        .unwrap_or_else(|| format!("{} {}", t("question-receipt.answer"), index + 1))
}
