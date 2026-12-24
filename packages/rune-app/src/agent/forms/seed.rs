//! Initial form draft seeding and coverage-aware draft reconciliation.
use super::{
    FieldKind,
    draft::{
        Draft, Drafts, MultiselectOrderEntry, MultiselectOrderSource, collect_choice_provenance,
        collect_hidden_provenance, exceeds_custom_input_budget, parse_custom_entries,
        remove_promoted_lines, strip_leaked_defaults,
    },
    external_url, field_kind, has_declared_options, is_line_editable_custom, normalized_options,
};
use crate::agent_api::{Form, FormOwner};
use rune::edit::TextEdit;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

fn all_declared_option_values(field: &Value) -> BTreeSet<String> {
    field["options"]
        .as_array()
        .map(|opts| {
            opts.iter()
                .filter_map(|o| o["value"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn declared_option_set(field: &Value) -> Option<BTreeSet<String>> {
    has_declared_options(field).then(|| all_declared_option_values(field))
}

fn fresh_draft(field: &Value, owner: &Arc<FormOwner>) -> Draft {
    let declared = declared_option_set(field);
    let hidden = field["hidden"] == true && field["type"] != "external";
    let mut d = Draft {
        owner: owner.clone(),
        kind: Some(field_kind(field)),
        declared_options: declared.clone(),
        hidden_only: hidden,
        external_url: external_url(field),
        ..Default::default()
    };
    let value = &field["default"];
    if field["type"] == "multiselect" {
        if let Some(opts) = &declared {
            d.prior_choice_values.extend_from_iter(opts.iter().cloned());
        }
        if hidden {
            if let Some(values) = value.as_array() {
                if values.len() > 64 {
                    d.oversized_multiselect_default = true;
                } else {
                    let allowed = normalized_options(field);
                    let mut items = Vec::with_capacity(values.len());
                    for entry in values {
                        if let Some(raw) = entry.as_str() {
                            if allowed.iter().any(|opt| opt.value == raw)
                                || declared.as_ref().is_some_and(|all| all.contains(raw))
                            {
                                d.prior_choice_values.insert(raw.to_string());
                            }
                            d.prior_hidden_values.insert(raw.to_string());
                            items.push(raw.to_string());
                        } else {
                            d.hidden_multiselect_invalid = true;
                        }
                    }
                    d.hidden_multiselect = Some(items);
                }
            } else if !value.is_null() {
                d.hidden_multiselect_invalid = true;
            }
        } else if let Some(values) = value.as_array() {
            if values.len() > 4096 {
                d.oversized_multiselect_default = true;
            } else {
                let allowed = normalized_options(field);
                let allow_custom = field["custom"] == true;
                let mut seen_preserved = HashSet::new();
                let mut editable_custom = Vec::new();
                let mut editable_utf16 = 0usize;
                let mut raw_default: Vec<MultiselectOrderEntry> = Vec::new();
                let mut overflow = false;
                for raw in values.iter().filter_map(Value::as_str) {
                    #[cfg(test)]
                    crate::agent::form_work::add(&crate::agent::form_work::DEFAULT_ITEMS, 1);
                    let is_allowed = allowed.iter().any(|opt| opt.value == raw);
                    let is_any_declared =
                        is_allowed || declared.as_ref().is_some_and(|all| all.contains(raw));
                    if is_allowed {
                        d.selected.insert(raw.to_string());
                        d.prior_choice_values.insert(raw.to_string());
                        if let Some(last) = raw_default.last_mut()
                            && last.value == raw
                            && last.source == MultiselectOrderSource::Selected
                        {
                            last.count = last.count.saturating_add(1);
                        } else {
                            raw_default.push(MultiselectOrderEntry {
                                value: raw.to_string(),
                                source: MultiselectOrderSource::Selected,
                                count: 1,
                            });
                        }
                    } else if is_any_declared {
                        // Declared outside the 64-option render cap: never hydrate into visible custom text.
                        d.prior_choice_values.insert(raw.to_string());
                    } else if allow_custom {
                        if !is_line_editable_custom(raw) {
                            if let Some(last) = raw_default.last_mut()
                                && last.value == raw
                                && last.source == MultiselectOrderSource::PreservedCustom
                            {
                                last.count = last.count.saturating_add(1);
                            } else {
                                raw_default.push(MultiselectOrderEntry {
                                    value: raw.to_string(),
                                    source: MultiselectOrderSource::PreservedCustom,
                                    count: 1,
                                });
                            }
                            if seen_preserved.insert(raw.to_string()) {
                                d.preserved_custom.push(raw.to_string());
                                d.preserved_custom_selected.insert(raw.to_string());
                            }
                        } else {
                            let sep_units = usize::from(!editable_custom.is_empty());
                            editable_utf16 = editable_utf16
                                .saturating_add(sep_units)
                                .saturating_add(raw.encode_utf16().count());
                            if editable_custom.len() >= 64 || editable_utf16 > 20_000 {
                                overflow = true;
                                break;
                            }
                            raw_default.push(MultiselectOrderEntry {
                                value: raw.to_string(),
                                source: MultiselectOrderSource::CustomText,
                                count: 1,
                            });
                            editable_custom.push(raw);
                        }
                    }
                    if raw_default.len() > 64 || d.preserved_custom.len() > 64 {
                        overflow = true;
                        break;
                    }
                }
                if overflow {
                    d.selected.clear();
                    d.preserved_custom.clear();
                    d.preserved_custom_selected.clear();
                    d.multiselect_order = None;
                    d.custom = TextEdit::new("");
                    d.oversized_multiselect_default = true;
                } else {
                    d.multiselect_order = Some(raw_default);
                    if !editable_custom.is_empty() {
                        d.custom = TextEdit::new(editable_custom.join("\n"));
                    }
                }
            }
        }
    } else if field["type"] == "string" && has_declared_options(field) {
        if let Some(opts) = &declared {
            d.prior_choice_values.extend_from_iter(opts.iter().cloned());
        }
        if let Some(raw) = value.as_str() {
            if hidden {
                d.prior_hidden_values.insert(raw.to_string());
            }
            let allowed = normalized_options(field);
            let is_allowed = allowed.iter().any(|opt| opt.value == raw);
            let is_any_declared =
                is_allowed || declared.as_ref().is_some_and(|all| all.contains(raw));
            if is_allowed {
                d.choice = Some(raw.to_string());
                d.prior_choice_values.insert(raw.to_string());
            } else if is_any_declared {
                // Declared outside the 64-option render cap: never hydrate into visible custom text.
                d.prior_choice_values.insert(raw.to_string());
                if hidden {
                    d.hidden_value = Some(raw.to_string());
                }
            } else if hidden {
                d.hidden_value = Some(raw.to_string());
            } else if field["custom"] == true {
                if raw.is_empty() {
                    d.has_string_value = true;
                } else {
                    d.custom = TextEdit::new(raw);
                }
            }
        }
    } else if matches!(field["type"].as_str(), Some("number" | "integer")) {
        if let Some(n) = value.as_f64().filter(|n| n.is_finite()) {
            let formatted = value.to_string();
            if hidden {
                d.prior_hidden_values.insert(formatted.clone());
                d.hidden_value = Some(formatted);
            } else {
                let _ = n;
                d.edit = TextEdit::new(formatted);
            }
        }
    } else if field["type"] == "string" {
        if let Some(raw) = value.as_str() {
            if hidden {
                d.prior_hidden_values.insert(raw.to_string());
                d.hidden_value = Some(raw.to_string());
            } else {
                d.edit = TextEdit::new(raw);
                d.has_string_value = true;
            }
        }
    } else if !value.is_null() {
        let formatted = value
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| value.to_string());
        if hidden {
            d.hidden_value = Some(formatted);
        } else {
            d.edit = TextEdit::new(formatted);
        }
    } else if field["type"] == "boolean" && !hidden {
        d.edit = TextEdit::new("false");
    }
    d.edit_baseline = d.edit.text.clone();
    d.custom_baseline = d.custom.text.clone();
    d
}

#[cfg(test)]
pub fn seed(forms: &[Form], drafts: &mut Drafts) {
    seed_with_coverage(forms, drafts, true);
}

pub(crate) fn seed_with_coverage(forms: &[Form], drafts: &mut Drafts, complete: bool) {
    drafts.retain(
        |(id, key), draft| match forms.iter().find(|f| f.id == *id) {
            Some(form) => form.fields.iter().any(|v| v["key"] == key.as_str()),
            None => !complete && draft.is_dirty(),
        },
    );
    for form in forms {
        let owner = Arc::new(form.owner.clone());
        for field in &form.fields {
            let key = field["key"].as_str().unwrap_or_default().to_string();
            let id = (form.id.clone(), key);
            let kind = field_kind(field);
            let Some(draft) = drafts.get_mut(&id) else {
                drafts.insert(id, fresh_draft(field, &owner));
                continue;
            };
            draft.owner = owner.clone();
            if draft
                .server_rejected_schema
                .as_ref()
                .is_some_and(|schema| schema != field)
            {
                draft.clear_server_rejected();
            }
            let hidden = field["hidden"] == true && field["type"] != "external";
            let draft_empty = draft.edit.text.is_empty()
                && draft.custom.text.is_empty()
                && draft.choice.is_none()
                && draft.selected.is_empty()
                && draft.preserved_custom_selected.is_empty()
                && !draft.external_acknowledged;
            // Fields seeded while hidden, or untouched/empty visible fields that become hidden,
            // reseed cleanly from the current schema while preserving lifetime choice provenance
            // and never leaking hidden defaults into visible editors.
            if draft.hidden_only || (hidden && (!draft.is_dirty() || draft_empty)) {
                let hidden_provenance = collect_hidden_provenance(draft);
                let choice_provenance = collect_choice_provenance(draft);
                let mut next = fresh_draft(field, &owner);
                strip_leaked_defaults(field, &mut next, &choice_provenance, &hidden_provenance);
                next.prior_choice_values.merge(choice_provenance);
                next.prior_hidden_values.merge(hidden_provenance);
                next.server_rejected_schema = draft.server_rejected_schema.take();
                next.server_rejected_value = draft.server_rejected_value.take();
                *draft = next;
                continue;
            }
            // Reseed incompatible drafts on field-kind transitions, carry choice provenance across
            // the field's lifetime, and keep hidden protocol defaults separate from display copy.
            if let Some(prev) = draft.kind
                && prev != kind
            {
                let hidden_provenance = collect_hidden_provenance(draft);
                let choice_provenance = collect_choice_provenance(draft);
                match (prev, kind) {
                    (FieldKind::StringOptions, FieldKind::StringFree) => {
                        let authored = std::mem::take(&mut draft.custom.text);
                        if !authored.is_empty() {
                            draft.edit = TextEdit::new(authored);
                            draft.edit_baseline = draft.edit.text.clone();
                            draft.custom = TextEdit::new("");
                            draft.custom_baseline.clear();
                            draft.selected.clear();
                            draft.preserved_custom.clear();
                            draft.preserved_custom_selected.clear();
                            draft.multiselect_order = None;
                            draft.oversized_multiselect_default = false;
                            draft.hidden_multiselect = None;
                            draft.hidden_multiselect_invalid = false;
                            draft.hidden_value = None;
                            draft.prior_choice_values = choice_provenance;
                            draft.prior_hidden_values = hidden_provenance;
                            draft.option_desc_reveals.clear();
                            draft.kind = Some(kind);
                            continue;
                        }
                        let mut next = fresh_draft(field, &owner);
                        strip_leaked_defaults(
                            field,
                            &mut next,
                            &choice_provenance,
                            &hidden_provenance,
                        );
                        next.prior_choice_values.merge(choice_provenance);
                        next.prior_hidden_values.merge(hidden_provenance);
                        *draft = next;
                        continue;
                    }
                    (FieldKind::StringFree, FieldKind::StringOptions) => {
                        if !draft.is_dirty() && draft.edit.text.is_empty() {
                            let mut next = fresh_draft(field, &owner);
                            strip_leaked_defaults(
                                field,
                                &mut next,
                                &choice_provenance,
                                &hidden_provenance,
                            );
                            next.prior_choice_values.merge(choice_provenance);
                            next.prior_hidden_values.merge(hidden_provenance);
                            *draft = next;
                            continue;
                        }
                        draft.hidden_value = None;
                        draft.prior_choice_values = choice_provenance;
                        draft.prior_hidden_values = hidden_provenance;
                        draft.kind = Some(kind);
                    }
                    _ => {
                        let mut next = fresh_draft(field, &owner);
                        strip_leaked_defaults(
                            field,
                            &mut next,
                            &choice_provenance,
                            &hidden_provenance,
                        );
                        next.prior_choice_values.merge(choice_provenance);
                        next.prior_hidden_values.merge(hidden_provenance);
                        *draft = next;
                        continue;
                    }
                }
            } else {
                draft.kind = Some(kind);
            }

            // Reconcile retained drafts against the field's current schema without mutating
            // untouched editors or selecting options that were already declared before refresh.
            let current_options = declared_option_set(field);
            if kind == FieldKind::Multiselect {
                if let Some(opts) = &current_options {
                    draft
                        .prior_choice_values
                        .extend_from_iter(opts.iter().cloned());
                }
                if !draft.edit.text.is_empty() {
                    draft.edit = TextEdit::new("");
                    draft.edit_baseline.clear();
                }
                draft.choice = None;
                let allowed = normalized_options(field);
                let allow_custom = field["custom"] == true;
                let prev_options = draft.declared_options.as_ref();
                let newly_declared: HashSet<_> = allowed
                    .iter()
                    .map(|opt| opt.value)
                    .filter(|value| prev_options.is_none_or(|prev| !prev.contains(*value)))
                    .collect();
                // Capture pending edits in wire order before refresh promotes every occurrence.
                if !newly_declared.is_empty()
                    && draft.is_custom_edited()
                    && parse_custom_entries(&draft.custom.text)
                        .iter()
                        .any(|entry| newly_declared.contains(entry.value.as_str()))
                {
                    draft.reconcile_committed_multiselect_custom(&[]);
                }
                if has_declared_options(field) {
                    draft.selected.retain(|selected| {
                        allowed.iter().any(|opt| opt.value == selected.as_str())
                    });
                }
                let mut remaining_preserved = Vec::new();
                let mut remaining_preserved_selected = BTreeSet::new();
                let mut promoted_preserved = HashSet::new();
                for item in std::mem::take(&mut draft.preserved_custom) {
                    let was_selected = draft.preserved_custom_selected.contains(&item);
                    if newly_declared.contains(item.as_str()) {
                        if was_selected {
                            promoted_preserved.insert(item.clone());
                            draft.selected.insert(item);
                        }
                    } else if allowed.iter().any(|opt| opt.value == item.as_str()) {
                        // Already declared: declared checkboxes own its selection state.
                    } else if allow_custom {
                        if was_selected {
                            remaining_preserved_selected.insert(item.clone());
                        }
                        remaining_preserved.push(item);
                    }
                }
                draft.preserved_custom = remaining_preserved;
                draft.preserved_custom_selected = remaining_preserved_selected;
                let custom_oversized = exceeds_custom_input_budget(&draft.custom.text);
                let mut newly_selected_counts: HashMap<String, usize> = HashMap::new();
                if !draft.custom.text.is_empty() {
                    // Promote newly declared custom lines first (skipping oversized drafts so
                    // refresh never allocates unbounded entries and retains the text for the user
                    // to trim), then discard any remaining custom text when custom input is disabled.
                    if !custom_oversized {
                        let mut newly_selected = Vec::new();
                        let was_dirty = draft.is_dirty();
                        if remove_promoted_lines(&mut draft.custom, |trimmed| {
                            if newly_declared.contains(trimmed) {
                                newly_selected.push(trimmed.to_string());
                                true
                            } else {
                                false
                            }
                        }) {
                            draft.custom_baseline = draft.custom.text.clone();
                            if was_dirty {
                                draft.text_dirty.set(true);
                            }
                        }
                        for item in newly_selected {
                            *newly_selected_counts.entry(item.clone()).or_insert(0) += 1;
                            draft.selected.insert(item);
                        }
                    }
                    if !allow_custom && !draft.custom.text.is_empty() {
                        draft.custom = TextEdit::new("");
                        draft.custom_baseline.clear();
                    }
                }
                if let Some(raw_items) = &mut draft.multiselect_order {
                    if !promoted_preserved.is_empty() {
                        for entry in raw_items.iter_mut() {
                            if entry.source == MultiselectOrderSource::PreservedCustom
                                && promoted_preserved.contains(&entry.value)
                            {
                                entry.source = MultiselectOrderSource::Selected;
                            }
                        }
                    }
                    if !newly_selected_counts.is_empty() {
                        for entry in raw_items.iter_mut() {
                            if entry.source == MultiselectOrderSource::CustomText
                                && let Some(rem) = newly_selected_counts.get_mut(&entry.value)
                                && *rem > 0
                            {
                                *rem -= 1;
                                entry.source = MultiselectOrderSource::Selected;
                            }
                        }
                    }
                    if custom_oversized {
                        raw_items.retain(|entry| match entry.source {
                            MultiselectOrderSource::Selected => {
                                draft.selected.contains(&entry.value)
                            }
                            MultiselectOrderSource::PreservedCustom => {
                                draft.preserved_custom_selected.contains(&entry.value)
                            }
                            MultiselectOrderSource::CustomText => allow_custom,
                        });
                    } else {
                        let custom_entries: HashSet<String> =
                            parse_custom_entries(&draft.custom.text)
                                .into_iter()
                                .map(|e| e.value)
                                .collect();
                        raw_items.retain(|entry| match entry.source {
                            MultiselectOrderSource::Selected => {
                                draft.selected.contains(&entry.value)
                            }
                            MultiselectOrderSource::PreservedCustom => {
                                draft.preserved_custom_selected.contains(&entry.value)
                            }
                            MultiselectOrderSource::CustomText => {
                                allow_custom && custom_entries.contains(&entry.value)
                            }
                        });
                    }
                }
            } else if kind == FieldKind::StringOptions {
                draft.selected.clear();
                draft.preserved_custom.clear();
                draft.preserved_custom_selected.clear();
                draft.multiselect_order = None;
                draft.oversized_multiselect_default = false;
                draft.hidden_multiselect = None;
                draft.hidden_multiselect_invalid = false;
                let allowed = normalized_options(field);
                let allow_custom = field["custom"] == true;
                let prev_options = draft.declared_options.as_ref();
                let is_newly_declared = |val: &str| {
                    allowed.iter().any(|opt| opt.value == val)
                        && prev_options.is_none_or(|prev| !prev.contains(val))
                };
                if let Some(opts) = &current_options {
                    draft
                        .prior_choice_values
                        .extend_from_iter(opts.iter().cloned());
                }
                if draft
                    .choice
                    .as_deref()
                    .is_some_and(|chosen| !allowed.iter().any(|opt| opt.value == chosen))
                {
                    draft.choice = None;
                }
                if !draft.edit.text.is_empty() {
                    let prior = std::mem::take(&mut draft.edit.text);
                    draft.edit = TextEdit::new("");
                    draft.edit_baseline.clear();
                    if allowed.iter().any(|opt| opt.value == prior.as_str()) {
                        draft.choice = Some(prior);
                        if !draft.custom.text.is_empty() {
                            draft.custom = TextEdit::new("");
                            draft.custom_baseline.clear();
                        }
                    } else if allow_custom && draft.custom.text.is_empty() {
                        draft.custom = TextEdit::new(prior);
                        draft.custom_baseline = draft.custom.text.clone();
                    }
                }
                if !draft.custom.text.is_empty() {
                    if is_newly_declared(draft.custom.text.as_str()) {
                        draft.choice = Some(draft.custom.text.clone());
                        draft.custom = TextEdit::new("");
                        draft.custom_baseline.clear();
                    } else if !allow_custom {
                        draft.custom = TextEdit::new("");
                        draft.custom_baseline.clear();
                    }
                }
            } else {
                draft.selected.clear();
                draft.preserved_custom.clear();
                draft.preserved_custom_selected.clear();
                draft.multiselect_order = None;
                draft.oversized_multiselect_default = false;
                draft.hidden_multiselect = None;
                draft.hidden_multiselect_invalid = false;
                draft.choice = None;
                if kind == FieldKind::External {
                    let next_url = external_url(field);
                    if draft.external_url != next_url {
                        draft.external_url = next_url;
                        draft.external_acknowledged = false;
                        draft.external_link_failed = false;
                        draft.external_link_seq = draft.external_link_seq.wrapping_add(1);
                    }
                    draft.hidden_value = None;
                } else if kind == FieldKind::StringFree {
                    if !hidden {
                        draft.hidden_value = None;
                    } else if draft.edit.text.is_empty() {
                        draft.hidden_value = field["default"].as_str().map(str::to_string);
                    }
                    if draft.edit.text.is_empty() && !draft.custom.text.is_empty() {
                        draft.edit = TextEdit::new(&draft.custom.text);
                        draft.edit_baseline = draft.edit.text.clone();
                    }
                } else if hidden && draft.edit.text.is_empty() {
                    let seeded = fresh_draft(field, &owner);
                    draft.hidden_value = seeded.hidden_value;
                } else {
                    draft.hidden_value = None;
                }
                if !draft.custom.text.is_empty() {
                    draft.custom = TextEdit::new("");
                    draft.custom_baseline.clear();
                }
            }
            if let Some(opts) = &current_options {
                draft.option_desc_reveals.retain(|k, _| opts.contains(k));
            } else {
                draft.option_desc_reveals.clear();
            }
            draft.declared_options = current_options;
        }
    }
}
