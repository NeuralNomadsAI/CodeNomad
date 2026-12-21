use super::Ui;
use crate::agent_forms;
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
                && p.detail.is_none()
                && (key == "allow_once" || (key == "allow_always" && p.can_save)))
        {
            return Some((key.to_string(), None));
        }
        if matches!(
            key,
            "permission-diff-retry"
                | "permission-diff-copy"
                | "permission-diff-previous"
                | "permission-diff-next"
        ) && p.diff.is_some()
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
            let Some(field_key) = field["key"].as_str() else {
                continue;
            };
            let matched = match field["type"].as_str() {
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
                    let options = agent_forms::normalized_options(field);
                    options.iter().any(|option| {
                        agent_forms::string_option_key(field_key, option.value) == key
                            || (option.description.is_some()
                                && agent_forms::option_desc_reveal_key(field_key, option.value)
                                    == key)
                    }) || (field["required"] != true
                        && key == agent_forms::clear_option_key(field_key))
                }
                Some("multiselect") => {
                    agent_forms::normalized_options(field).iter().any(|option| {
                        agent_forms::multi_option_key(field_key, option.value) == key
                            || (option.description.is_some()
                                && agent_forms::option_desc_reveal_key(field_key, option.value)
                                    == key)
                    }) || (field["custom"] == true
                        && a.drafts
                            .get(&(f.id.clone(), field_key.to_string()))
                            .is_some_and(|d| {
                                d.preserved_custom
                                    .iter()
                                    .any(|raw| agent_forms::multi_option_key(field_key, raw) == key)
                            }))
                }
                _ => false,
            };
            if matched {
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
