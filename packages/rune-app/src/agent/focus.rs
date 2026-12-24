use super::Ui;
use crate::{
    agent_api::{Form, PermissionReviewDetail},
    agent_forms::{self, Drafts},
};

pub(super) enum FocusedChoice {
    Radio {
        field_idx: usize,
        field_key: String,
        value: String,
    },
    Checkbox {
        field_idx: usize,
        field_key: String,
        value: String,
        preserved_custom: bool,
    },
}

fn field_owns_control(
    form_id: &str,
    field: &serde_json::Value,
    drafts: &Drafts,
    key: &str,
    include_containers: bool,
) -> bool {
    let Some(field_key) = field["key"].as_str() else {
        return false;
    };
    if include_containers
        && (key == agent_forms::field_group_key(field_key)
            || key == agent_forms::field_container_key(field_key))
    {
        return true;
    }
    match field["type"].as_str() {
        Some("boolean") => {
            key == agent_forms::bool_option_key(field_key, "true")
                || key == agent_forms::bool_option_key(field_key, "false")
        }
        Some("external") => {
            agent_forms::external_url(field).is_some()
                && (key == agent_forms::external_link_key(field_key)
                    || key == agent_forms::external_copy_key(field_key)
                    || key == agent_forms::external_ack_key(field_key))
        }
        Some("string") => {
            agent_forms::normalized_options(field).iter().any(|option| {
                agent_forms::string_option_key(field_key, option.value) == key
                    || (option.description.is_some()
                        && agent_forms::option_desc_reveal_key(field_key, option.value) == key)
            }) || (field["required"] != true && key == agent_forms::clear_option_key(field_key))
        }
        Some("multiselect") => {
            agent_forms::normalized_options(field).iter().any(|option| {
                agent_forms::multi_option_key(field_key, option.value) == key
                    || (option.description.is_some()
                        && agent_forms::option_desc_reveal_key(field_key, option.value) == key)
            }) || (field["custom"] == true
                && drafts
                    .get(&(form_id.to_owned(), field_key.to_owned()))
                    .is_some_and(|d| {
                        d.preserved_custom
                            .iter()
                            .take(64)
                            .any(|raw| agent_forms::multi_option_key(field_key, raw) == key)
                    }))
                || key == agent_forms::clear_option_key(field_key)
        }
        _ => false,
    }
}

pub(super) fn focused_form_choice(
    form: &Form,
    drafts: &Drafts,
    focused: Option<&str>,
) -> Option<FocusedChoice> {
    let focused = focused?;
    for (field_idx, field) in form.fields.iter().enumerate() {
        let Some(field_key) = field["key"].as_str() else {
            continue;
        };
        let options = agent_forms::normalized_options(field);
        match field["type"].as_str() {
            Some("string") => {
                if let Some(option) = options
                    .into_iter()
                    .find(|o| agent_forms::string_option_key(field_key, o.value) == focused)
                {
                    return Some(FocusedChoice::Radio {
                        field_idx,
                        field_key: field_key.to_owned(),
                        value: option.value.to_owned(),
                    });
                }
            }
            Some("multiselect") => {
                if let Some(option) = options
                    .into_iter()
                    .find(|o| agent_forms::multi_option_key(field_key, o.value) == focused)
                {
                    return Some(FocusedChoice::Checkbox {
                        field_idx,
                        field_key: field_key.to_owned(),
                        value: option.value.to_owned(),
                        preserved_custom: false,
                    });
                }
                if let Some(raw) = drafts
                    .get(&(form.id.clone(), field_key.to_owned()))
                    .and_then(|d| {
                        d.preserved_custom
                            .iter()
                            .take(64)
                            .find(|raw| agent_forms::multi_option_key(field_key, raw) == focused)
                    })
                {
                    return Some(FocusedChoice::Checkbox {
                        field_idx,
                        field_key: field_key.to_owned(),
                        value: raw.clone(),
                        preserved_custom: true,
                    });
                }
            }
            _ => {}
        }
    }
    None
}

pub(super) fn focused_form_field_index(
    form: &Form,
    drafts: &Drafts,
    focused: Option<&str>,
) -> Option<usize> {
    let focused = focused?;
    form.fields
        .iter()
        .position(|field| field_owns_control(&form.id, field, drafts, focused, true))
}

pub fn navigation_blocked(s: &crate::State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if s.phase == crate::Phase::RestoreFailed {
        return false;
    }
    s.agent.as_ref().is_some_and(Ui::navigation_blocked)
}

pub(crate) fn focused_field_key(s: &crate::State) -> Option<(String, Option<String>)> {
    let a = s.agent.as_ref()?;
    if a.picker && a.search.focused {
        return Some(("model-search".into(), None));
    }
    if let Some(p) = a.permissions.iter().find(|p| p.id == a.selected)
        && a.reasons.get(&p.id).is_some_and(|e| e.focused)
    {
        return Some((
            format!("reason-{}", p.id),
            Some(format!("pending-content-{}", p.id)),
        ));
    }
    if let Some(f) = a.forms.iter().find(|f| f.id == a.selected) {
        let (active_fields, _) = agent_forms::active_fields(f, &a.drafts);
        let region = format!("pending-content-{}", f.id);
        for field in active_fields
            .into_iter()
            .filter(|field| field["hidden"] != true)
        {
            let Some(key) = field["key"].as_str() else {
                continue;
            };
            let Some(d) = a.drafts.get(&(f.id.clone(), key.to_string())) else {
                continue;
            };
            if d.edit.focused {
                return Some((agent_forms::field_editor_key(key), Some(region)));
            }
            if d.custom.focused {
                return Some((agent_forms::custom_editor_key(key), Some(region)));
            }
        }
    }
    None
}
pub(crate) fn focused_control_key(
    s: &crate::State,
    focused: Option<&str>,
) -> Option<(String, Option<String>)> {
    if let Some(field) = focused_field_key(s) {
        return Some(field);
    }
    let key = focused?;
    let a = s.agent.as_ref()?;
    if key == "controls-refresh" && a.error {
        return Some((key.to_string(), None));
    }
    if matches!(
        key,
        "pending-toggle"
            | "pending-collapsed-pill"
            | "pending-view-conversation"
            | "pending-external-preview"
    ) && !a.ids().is_empty()
    {
        return Some((key.to_string(), None));
    }
    if matches!(key, "pending-prev" | "pending-next") && a.ids().len() > 1 {
        return Some((key.to_string(), None));
    }
    if let Some(p) = a.permissions.iter().find(|p| p.id == a.selected) {
        if key == "reject"
            || (p.supported
                && !matches!(
                    p.detail,
                    Some(PermissionReviewDetail::Deferred | PermissionReviewDetail::Unavailable)
                )
                && (key == "allow_once" || (key == "allow_always" && p.can_save)))
        {
            return Some((key.to_string(), None));
        }
        if (matches!(
            key,
            "permission-diff-retry"
                | "permission-diff-copy"
                | "permission-diff-previous"
                | "permission-diff-next"
        ) || key.strip_prefix("permission-diff-source-") == Some(p.id.as_str()))
            && p.diff.is_some()
        {
            return Some((key.to_string(), Some(format!("pending-content-{}", p.id))));
        }
        if (matches!(
            key,
            "permission-review-load"
                | "permission-review-retry"
                | "permission-review-copy"
                | "permission-review-previous"
                | "permission-review-next"
                | "permission-review-tools"
        ) || key.strip_prefix("permission-review-source-") == Some(p.id.as_str()))
            && p.detail.is_some()
        {
            return Some((key.to_string(), Some(format!("pending-content-{}", p.id))));
        }
        if !p.action.is_empty() && key == rune_theme_codenomad::form_controls::FORM_FOCUS_ANCHOR {
            return Some((key.to_string(), Some(format!("pending-content-{}", p.id))));
        }
    }
    if matches!(key, "answer-question" | "cancel-question")
        && a.forms.iter().any(|f| f.id == a.selected)
    {
        return Some((key.to_string(), None));
    }
    if a.picker
        && a.models.iter().any(|model| {
            format!("model-{}", model.reference) == key
                || format!("model-recent-{}", model.reference) == key
        })
    {
        return Some((key.to_string(), Some("model-list".into())));
    }
    if let Some(f) = a.forms.iter().find(|f| f.id == a.selected) {
        let (active_fields, _) = agent_forms::active_fields(f, &a.drafts);
        let region = format!("pending-content-{}", f.id);
        if key == rune_theme_codenomad::form_controls::FORM_FOCUS_ANCHOR {
            return Some((key.to_string(), Some(region)));
        }
        for field in active_fields
            .into_iter()
            .filter(|field| field["type"] == "external" || field["hidden"] != true)
        {
            if field_owns_control(&f.id, field, &a.drafts, key, false) {
                return Some((key.to_string(), Some(region)));
            }
        }
    }
    None
}
pub(crate) fn focused_form_editor_utf16(s: &crate::State) -> Option<usize> {
    let a = s.agent.as_ref()?;
    let f = a.forms.iter().find(|f| f.id == a.selected)?;
    let (active_fields, _) = agent_forms::active_fields(f, &a.drafts);
    for field in active_fields
        .into_iter()
        .filter(|field| field["hidden"] != true)
    {
        let Some(key) = field["key"].as_str() else {
            continue;
        };
        let Some(d) = a.drafts.get(&(f.id.clone(), key.to_string())) else {
            continue;
        };
        if d.edit.focused {
            return Some(d.edit.text.encode_utf16().count());
        }
        if d.custom.focused {
            return Some(d.custom.text.encode_utf16().count());
        }
    }
    None
}
pub(crate) fn focused_field_edit(s: &crate::State) -> Option<&rune::TextEdit> {
    let a = s.agent.as_ref()?;
    if a.picker && a.search.focused {
        return Some(&a.search);
    }
    if let Some(p) = a.permissions.iter().find(|p| p.id == a.selected)
        && let Some(edit) = a.reasons.get(&p.id)
        && edit.focused
    {
        return Some(edit);
    }
    if let Some(f) = a.forms.iter().find(|f| f.id == a.selected) {
        let (active_fields, _) = agent_forms::active_fields(f, &a.drafts);
        for field in active_fields
            .into_iter()
            .filter(|field| field["hidden"] != true)
        {
            let Some(key) = field["key"].as_str() else {
                continue;
            };
            let Some(d) = a.drafts.get(&(f.id.clone(), key.to_string())) else {
                continue;
            };
            if d.edit.focused {
                return Some(&d.edit);
            }
            if d.custom.focused {
                return Some(&d.custom);
            }
        }
    }
    None
}
