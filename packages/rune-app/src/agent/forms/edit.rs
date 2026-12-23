//! Draft edits shared by every place that shows a form.
use super::{Drafts, normalized_options};
use crate::agent_api::Form;

/// Commits custom multiselect entries once their editor loses focus.
pub(crate) fn reconcile_custom_focus(forms: &[Form], drafts: &mut Drafts) -> bool {
    let mut changed = false;
    for form in forms {
        for field in &form.fields {
            if field["type"] != "multiselect" || field["custom"] != true {
                continue;
            }
            let Some(key) = field["key"].as_str() else {
                continue;
            };
            let Some(draft) = drafts.get_mut(&(form.id.clone(), key.to_string())) else {
                continue;
            };
            if draft.custom.focused {
                draft.custom_was_focused = true;
            } else if draft.custom_was_focused {
                let options = normalized_options(field);
                if draft.reconcile_committed_multiselect_custom(&options) {
                    changed = true;
                }
            }
        }
    }
    changed
}

pub(crate) fn toggle_multiselect_option(
    forms: &[Form],
    drafts: &mut Drafts,
    identity: &(String, String),
    value: &str,
    preserved_custom: bool,
) -> bool {
    match drafts.get_mut(identity) {
        Some(d) if !d.oversized_multiselect_default => {
            if d.custom.focused || d.custom_was_focused {
                d.custom.focused = false;
                d.custom_was_focused = true;
            }
        }
        _ => return false,
    }
    reconcile_custom_focus(forms, drafts);
    let Some(d) = drafts.get_mut(identity) else {
        return false;
    };
    if preserved_custom {
        d.toggle_preserved_custom(value);
    } else {
        d.toggle(value);
    }
    true
}
