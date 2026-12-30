//! Form activation predicates, field validation, and conditional answer evaluation.
use super::super::string_constraints;
use super::{
    draft::{Draft, Drafts, MultiselectOrderSource, ValidationError, parse_custom_entries},
    external_url, field_unanswerable_budgeted, has_declared_options, normalized_options,
    parse_f64_bound, parse_u64_bound, valid_bounds, valid_options_shape,
};
use crate::agent_api::Form;
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};

fn json_value_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => {
            x == y || matches!((x.as_f64(), y.as_f64()), (Some(xf), Some(yf)) if xf == yf)
        }
        _ => a == b,
    }
}

pub fn active(field: &Value, values: &serde_json::Map<String, Value>) -> bool {
    if field["type"] == "external" {
        return true;
    }
    field["when"].as_array().is_none_or(|rules| {
        rules.iter().all(|rule| {
            let Some(value) = rule["key"].as_str().and_then(|k| values.get(k)) else {
                return false;
            };
            let equal = if let Some(items) = value.as_array() {
                items.iter().any(|item| json_value_eq(item, &rule["value"]))
            } else {
                json_value_eq(value, &rule["value"])
            };
            if rule["op"] == "eq" {
                equal
            } else if rule["op"] == "neq" {
                !equal
            } else {
                false
            }
        })
    })
}
#[cfg(test)]
pub fn supported(form: &Form) -> bool {
    let mut budget = string_constraints::MatchBudget::new();
    supported_budgeted(form, &mut budget)
}

pub fn supported_budgeted(form: &Form, budget: &mut string_constraints::MatchBudget) -> bool {
    let mut keys = BTreeSet::new();
    form.fields.iter().all(|f| {
        f["key"].as_str().is_some_and(|k| {
            !k.is_empty()
                && k.len() <= 256
                && !matches!(k, "__proto__" | "constructor" | "prototype")
                && keys.insert(k)
        }) && matches!(
            f["type"].as_str(),
            Some("string" | "number" | "integer" | "boolean" | "multiselect" | "external")
        ) && (f["when"].as_array().is_some()
            || (valid_options_shape(f)
                && valid_bounds(f)
                && string_constraints::valid_string_constraints(f)
                && !field_unanswerable_budgeted(f, budget)))
    })
}
pub fn free_string_has_explicit_empty(field: &Value, d: &Draft) -> bool {
    if field["type"] != "string"
        || has_declared_options(field)
        || field["required"] == true
        || field["hidden"] == true
        || !d.edit.text.is_empty()
        || d.explicitly_cleared_empty
    {
        return false;
    }
    if d.is_dirty() {
        let Ok(min_len) = parse_u64_bound(field, "minLength") else {
            return false;
        };
        if !min_len.is_none_or(|m| m == 0) {
            return false;
        }
        let mut budget = string_constraints::MatchBudget::new();
        string_constraints::matches_string_constraints_budgeted(field, "", &mut budget)
            .is_ok_and(|outcome| outcome != string_constraints::MatchOutcome::NoMatch)
    } else {
        d.has_string_value
    }
}

#[cfg(test)]
pub fn validate(field: &Value, d: &Draft) -> Result<Option<Value>, ValidationError> {
    let mut budget = string_constraints::MatchBudget::new();
    validate_budgeted(field, d, &mut budget)
}

#[cfg(test)]
pub fn validate_budgeted(
    field: &Value,
    d: &Draft,
    budget: &mut string_constraints::MatchBudget,
) -> Result<Option<Value>, ValidationError> {
    validate_budgeted_with_deferred_inner(field, d, budget, None).map(|(value, _)| value)
}

fn validate_budgeted_with_deferred(
    field: &Value,
    d: &Draft,
    budget: &mut string_constraints::MatchBudget,
) -> Result<(Option<Value>, bool), ValidationError> {
    validate_budgeted_with_deferred_inner(field, d, budget, None)
}

fn validate_budgeted_with_deferred_inner(
    field: &Value,
    d: &Draft,
    budget: &mut string_constraints::MatchBudget,
    rejected_when: Option<&mut Option<Value>>,
) -> Result<(Option<Value>, bool), ValidationError> {
    if !valid_options_shape(field)
        || !valid_bounds(field)
        || !string_constraints::valid_string_schema(field)
    {
        return Err(ValidationError::Unsupported);
    }
    let text = d.edit.text.as_str();
    if !codenomad_client::within_utf16_units(text, 20_000)
        || !codenomad_client::within_utf16_units(&d.custom.text, 20_000)
        || d.choice
            .as_deref()
            .is_some_and(|c| !codenomad_client::within_utf16_units(c, 20_000))
        || d.hidden_value
            .as_deref()
            .is_some_and(|h| !codenomad_client::within_utf16_units(h, 20_000))
    {
        return Err(ValidationError::TooLong { max: 20_000 });
    }
    match field["type"].as_str() {
        Some("string") => {
            let min_len =
                parse_u64_bound(field, "minLength").map_err(|()| ValidationError::Unsupported)?;
            let max_len =
                parse_u64_bound(field, "maxLength").map_err(|()| ValidationError::Unsupported)?;
            if has_declared_options(field) {
                if !text.is_empty() {
                    return Err(ValidationError::Unsupported);
                }
                let allow_custom = field["custom"] == true;
                let hidden_explicit = field["hidden"] == true && d.custom.text.is_empty();
                let custom_opt = if hidden_explicit {
                    d.hidden_value.as_deref()
                } else if !d.custom.text.is_empty() {
                    Some(d.custom.text.as_str())
                } else {
                    None
                };
                if !allow_custom && custom_opt.is_some_and(|v| !v.is_empty()) {
                    return Err(ValidationError::Unsupported);
                }
                let (selected_text, from_custom) = if allow_custom
                    && let Some(custom_val) = custom_opt
                    && (!custom_val.is_empty() || hidden_explicit)
                {
                    (Some(custom_val), true)
                } else if let Some(choice) = d.choice.as_deref() {
                    (Some(choice), false)
                } else if allow_custom && !d.is_dirty() && d.has_string_value {
                    (Some(""), true)
                } else {
                    (None, false)
                };
                let Some(selected_text) = selected_text else {
                    return if field["required"] == true {
                        Err(ValidationError::Required)
                    } else {
                        Ok((None, false))
                    };
                };
                if field["required"] == true && selected_text.is_empty() {
                    return Err(ValidationError::Required);
                }
                let options = normalized_options(field);
                let is_declared = options.iter().any(|o| o.value == selected_text);
                if !from_custom && !is_declared {
                    return Err(ValidationError::SelectDeclaredOption);
                }
                let raw_options_empty = field["options"].as_array().is_some_and(Vec::is_empty);
                let normalized_dt = if from_custom
                    && raw_options_empty
                    && field["format"] == "date-time"
                    && !hidden_explicit
                    && d.is_dirty()
                {
                    if string_constraints::is_local_date_time_without_zone(selected_text) {
                        let Some(norm) =
                            string_constraints::normalize_edited_local_date_time(selected_text)
                        else {
                            return Err(ValidationError::InvalidFormat);
                        };
                        Some(norm)
                    } else {
                        None
                    }
                } else {
                    None
                };
                let effective = normalized_dt.as_deref().unwrap_or(selected_text);
                let n = effective.encode_utf16().count() as u64;
                if let Some(m) = min_len
                    && n < m
                {
                    return Err(ValidationError::TooShort { min: m });
                }
                if let Some(m) = max_len
                    && n > m
                {
                    return Err(ValidationError::TooLong { max: m });
                }
                match string_constraints::matches_string_constraints_budgeted(
                    field, effective, budget,
                )
                .map_err(|()| ValidationError::Unsupported)?
                {
                    string_constraints::MatchOutcome::Matched => {
                        return Ok((Some(json!(effective)), false));
                    }
                    string_constraints::MatchOutcome::NoMatch => {
                        return Err(ValidationError::InvalidFormat);
                    }
                    string_constraints::MatchOutcome::Deferred => {
                        if d.is_server_rejected(field, effective) {
                            if let Some(slot) = rejected_when {
                                *slot = Some(json!(effective));
                            }
                            return Err(ValidationError::InvalidFormat);
                        }
                        return Ok((Some(json!(effective)), true));
                    }
                }
            }
            let hidden_present =
                field["hidden"] == true && text.is_empty() && d.hidden_value.is_some();
            let empty_present = if text.is_empty() && !hidden_present && !d.explicitly_cleared_empty
            {
                if d.is_dirty() {
                    field["required"] != true
                        && min_len.is_none_or(|m| m == 0)
                        && string_constraints::matches_string_constraints_budgeted(
                            field, "", budget,
                        )
                        .is_ok_and(|outcome| outcome != string_constraints::MatchOutcome::NoMatch)
                } else {
                    d.has_string_value
                }
            } else {
                false
            };
            let effective_raw = if hidden_present {
                d.hidden_value.as_deref().unwrap_or("")
            } else {
                text
            };
            if effective_raw.is_empty() && !hidden_present && !empty_present {
                return if field["required"] == true {
                    Err(ValidationError::Required)
                } else {
                    Ok((None, false))
                };
            }
            if field["required"] == true && effective_raw.is_empty() {
                return Err(ValidationError::Required);
            }
            let normalized_dt = if field["format"] == "date-time" && !hidden_present && d.is_dirty()
            {
                if string_constraints::is_local_date_time_without_zone(effective_raw) {
                    let Some(norm) =
                        string_constraints::normalize_edited_local_date_time(effective_raw)
                    else {
                        return Err(ValidationError::InvalidFormat);
                    };
                    Some(norm)
                } else {
                    None
                }
            } else {
                None
            };
            let effective = normalized_dt.as_deref().unwrap_or(effective_raw);
            let n = effective.encode_utf16().count() as u64;
            if let Some(m) = min_len
                && n < m
            {
                return Err(ValidationError::TooShort { min: m });
            }
            if let Some(m) = max_len
                && n > m
            {
                return Err(ValidationError::TooLong { max: m });
            }
            match string_constraints::matches_string_constraints_budgeted(field, effective, budget)
                .map_err(|()| ValidationError::Unsupported)?
            {
                string_constraints::MatchOutcome::Matched => Ok((Some(json!(effective)), false)),
                string_constraints::MatchOutcome::NoMatch => Err(ValidationError::InvalidFormat),
                string_constraints::MatchOutcome::Deferred => {
                    if d.is_server_rejected(field, effective) {
                        if let Some(slot) = rejected_when {
                            *slot = Some(json!(effective));
                        }
                        return Err(ValidationError::InvalidFormat);
                    }
                    Ok((Some(json!(effective)), true))
                }
            }
        }
        Some("number" | "integer") => {
            let minimum =
                parse_f64_bound(field, "minimum").map_err(|()| ValidationError::Unsupported)?;
            let maximum =
                parse_f64_bound(field, "maximum").map_err(|()| ValidationError::Unsupported)?;
            let effective = if field["hidden"] == true && text.is_empty() {
                d.hidden_value.as_deref().unwrap_or("")
            } else {
                text
            };
            if effective.trim().is_empty() {
                return if field["required"] == true {
                    Err(ValidationError::Required)
                } else {
                    Ok((None, false))
                };
            }
            let n = effective
                .parse::<f64>()
                .map_err(|_| ValidationError::NotNumber)?;
            if !n.is_finite() {
                return Err(ValidationError::NotNumber);
            }
            if field["type"] == "integer" && n.fract() != 0.0 {
                return Err(ValidationError::NotInteger);
            }
            if let Some(m) = minimum
                && n < m
            {
                return Err(ValidationError::BelowMin { min: m });
            }
            if let Some(m) = maximum
                && n > m
            {
                return Err(ValidationError::AboveMax { max: m });
            }
            if field["type"] == "integer" && n >= i64::MIN as f64 && n <= i64::MAX as f64 {
                let i = n as i64;
                if (i as f64) == n {
                    return Ok((Some(json!(i)), false));
                }
            }
            Ok((Some(json!(n)), false))
        }
        Some("boolean") => {
            let effective = if field["hidden"] == true && text.is_empty() {
                d.hidden_value.as_deref().unwrap_or("")
            } else {
                text
            };
            match effective {
                "true" => Ok((Some(json!(true)), false)),
                "false" => Ok((Some(json!(false)), false)),
                _ => {
                    if field["required"] == true {
                        Err(ValidationError::Required)
                    } else {
                        Ok((None, false))
                    }
                }
            }
        }
        Some("multiselect") => {
            let min_items =
                parse_u64_bound(field, "minItems").map_err(|()| ValidationError::Unsupported)?;
            let max_items =
                parse_u64_bound(field, "maxItems").map_err(|()| ValidationError::Unsupported)?;
            if min_items.is_some_and(|lo| lo > max_items.unwrap_or(32).min(32)) {
                return Err(ValidationError::Unsupported);
            }
            let options = normalized_options(field);
            let is_declared = |entry: &str| options.iter().any(|o| o.value == entry);
            let allow_custom = field["custom"] == true;
            if d.oversized_multiselect_default {
                return Err(ValidationError::TooManyItems {
                    max: max_items.unwrap_or(32).min(32),
                });
            }
            if field["hidden"] == true && d.hidden_only {
                if d.hidden_multiselect_invalid {
                    return Err(ValidationError::Unsupported);
                }
                let Some(raw_items) = d.hidden_multiselect.as_ref() else {
                    return if field["required"] == true {
                        Err(ValidationError::Required)
                    } else {
                        Ok((None, false))
                    };
                };
                let mut hidden_items = Vec::new();
                for item in raw_items {
                    if !codenomad_client::within_utf16_units(item, 20_000) {
                        return Err(ValidationError::TooLong { max: 20_000 });
                    }
                    if is_declared(item) || allow_custom {
                        hidden_items.push(item.clone());
                    } else {
                        return Err(ValidationError::SelectDeclaredOption);
                    }
                }
                let count = hidden_items.len() as u64;
                if count > 32 {
                    return Err(ValidationError::TooManyItems { max: 32 });
                }
                if let Some(m) = max_items
                    && count > m
                {
                    return Err(ValidationError::TooManyItems { max: m });
                }
                if let Some(m) = min_items
                    && count < m
                {
                    return Err(ValidationError::TooFewItems { min: m });
                }
                if field["required"] == true && count == 0 {
                    return Err(ValidationError::Required);
                }
                return Ok((Some(json!(hidden_items)), false));
            }
            let mut parsed_custom = Vec::new();
            if allow_custom {
                for entry in parse_custom_entries(&d.custom.text) {
                    if entry.value.is_empty() {
                        continue;
                    }
                    parsed_custom.push(entry.value);
                }
            }
            if field["options"].as_array().is_some()
                && d.selected.iter().any(|value| !is_declared(value))
            {
                return Err(ValidationError::SelectDeclaredOption);
            }
            // Build ordered answer: preserve untouched default order and multiplicity across
            // checkbox edits, and honor exact user-typed custom order once custom text is edited.
            let custom_edited = d.is_custom_edited();
            let mut custom_counts: HashMap<&str, usize> = HashMap::new();
            if !custom_edited {
                for item in &parsed_custom {
                    *custom_counts.entry(item.as_str()).or_insert(0) += 1;
                }
            }
            let mut values = Vec::new();
            let mut total_count: u64 = 0;
            let mut has_too_long = false;
            let mut push_val = |item: &str, count: usize| {
                if count == 0 {
                    return;
                }
                if !has_too_long && !codenomad_client::within_utf16_units(item, 20_000) {
                    has_too_long = true;
                }
                let prev = total_count;
                total_count = total_count.saturating_add(count as u64);
                if prev <= 32 {
                    let take = count.min((33 - prev) as usize);
                    for _ in 0..take {
                        values.push(item.to_string());
                    }
                }
            };
            let mut emitted_selected: HashSet<String> = HashSet::new();
            let mut emitted_preserved: HashSet<String> = HashSet::new();
            if let Some(order) = &d.multiselect_order {
                for entry in order {
                    match entry.source {
                        MultiselectOrderSource::Selected => {
                            if d.selected.contains(&entry.value) {
                                emitted_selected.insert(entry.value.clone());
                                push_val(&entry.value, entry.count);
                            }
                        }
                        MultiselectOrderSource::PreservedCustom => {
                            if allow_custom
                                && d.preserved_custom_selected.contains(&entry.value)
                                && !is_declared(&entry.value)
                            {
                                emitted_preserved.insert(entry.value.clone());
                                push_val(&entry.value, entry.count);
                            }
                        }
                        MultiselectOrderSource::CustomText => {
                            if allow_custom
                                && !custom_edited
                                && let Some(rem) = custom_counts.get_mut(entry.value.as_str())
                                && *rem > 0
                            {
                                let take = (*rem).min(entry.count);
                                *rem -= take;
                                push_val(&entry.value, take);
                            }
                        }
                    }
                }
            }
            for item in &d.selected {
                if !emitted_selected.contains(item) {
                    push_val(item, 1);
                }
            }
            if allow_custom {
                for item in &d.preserved_custom {
                    if d.preserved_custom_selected.contains(item)
                        && !is_declared(item)
                        && !emitted_preserved.contains(item)
                    {
                        push_val(item, 1);
                    }
                }
                if custom_edited {
                    // Match Solid (`[...selectedOptions, ...custom]`) and OpenCode by preserving
                    // multiplicity across checked checkboxes and custom input entries.
                    for item in &parsed_custom {
                        push_val(item, 1);
                    }
                } else {
                    for item in &parsed_custom {
                        if let Some(rem) = custom_counts.get_mut(item.as_str())
                            && *rem > 0
                        {
                            *rem -= 1;
                            push_val(item, 1);
                        }
                    }
                }
            }
            if total_count == 0 && !d.is_dirty() && d.multiselect_order.is_none() {
                if let Some(m) = min_items
                    && m > 0
                {
                    return Err(ValidationError::TooFewItems { min: m });
                }
                return if field["required"] == true {
                    Err(ValidationError::Required)
                } else {
                    Ok((None, false))
                };
            }
            if has_too_long {
                return Err(ValidationError::TooLong { max: 20_000 });
            }
            let count = total_count;
            if count > 32 {
                return Err(ValidationError::TooManyItems { max: 32 });
            }
            if let Some(m) = max_items
                && count > m
            {
                return Err(ValidationError::TooManyItems { max: m });
            }
            if let Some(m) = min_items
                && count < m
            {
                return Err(ValidationError::TooFewItems { min: m });
            }
            if field["required"] == true && count == 0 {
                return Err(ValidationError::Required);
            }
            Ok((Some(json!(values)), false))
        }
        Some("external") => {
            if external_url(field).is_none() {
                return Err(ValidationError::Unsupported);
            }
            if d.external_acknowledged {
                Ok((Some(json!(true)), false))
            } else {
                Err(ValidationError::Required)
            }
        }
        _ => Err(ValidationError::Unsupported),
    }
}

pub fn visible_validation_error_for(err: &ValidationError, d: &Draft) -> Option<ValidationError> {
    if !d.is_dirty() {
        if *err == ValidationError::Required {
            return None;
        }
        if matches!(err, ValidationError::TooFewItems { .. })
            && d.selected.is_empty()
            && d.preserved_custom_selected.is_empty()
            && d.custom.text.trim().is_empty()
        {
            return None;
        }
    }
    Some(err.clone())
}

#[cfg(test)]
pub fn value(field: &Value, d: &Draft) -> Result<Option<Value>, ()> {
    validate(field, d).map_err(|_| ())
}

pub struct FormEvaluation<'a> {
    pub supported: bool,
    pub active: Vec<(&'a Value, Result<Option<Value>, ValidationError>)>,
    pub has_unanswerable_active: bool,
    pub has_invalid_hidden_active: bool,
    pub can_answer: bool,
}

/// Evaluate schema support, active fields, validation errors, and submit readiness in one pass
/// sharing a single regex work budget.
pub fn evaluate_form<'a>(form: &'a Form, drafts: &Drafts) -> FormEvaluation<'a> {
    let mut budget = string_constraints::MatchBudget::new();
    let supported = supported_budgeted(form, &mut budget);
    let active = evaluate_active_fields(form, drafts, &mut budget);
    let has_unanswerable_active = active.iter().any(|(f, _)| {
        f["when"].as_array().is_some() && field_unanswerable_budgeted(f, &mut budget)
    });
    let has_invalid_hidden_active = active
        .iter()
        .any(|(f, res)| f["hidden"] == true && res.is_err());
    let can_answer = supported && active.iter().all(|(_, res)| res.is_ok());
    FormEvaluation {
        supported,
        active,
        has_unanswerable_active,
        has_invalid_hidden_active,
        can_answer,
    }
}

pub fn evaluate_active_fields<'a>(
    form: &'a Form,
    drafts: &Drafts,
    budget: &mut string_constraints::MatchBudget,
) -> Vec<(&'a Value, Result<Option<Value>, ValidationError>)> {
    let mut active_list = Vec::new();
    let mut out = serde_json::Map::new();
    for field in &form.fields {
        if !active(field, &out) {
            continue;
        }
        let mut rejected_when = None;
        let result = field["key"]
            .as_str()
            .and_then(|k| drafts.get(&(form.id.clone(), k.into())))
            .map_or(Err(ValidationError::Unsupported), |d| {
                validate_budgeted_with_deferred_inner(field, d, budget, Some(&mut rejected_when))
                    .map(|(value, _)| value)
            });
        if let Some(v) = result
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .or(rejected_when.as_ref())
            && let Some(key) = field["key"].as_str()
        {
            out.insert(key.into(), v.clone());
        }
        active_list.push((field, result));
    }
    active_list
}
pub fn active_fields<'a>(
    form: &'a Form,
    drafts: &Drafts,
) -> (Vec<&'a Value>, serde_json::Map<String, Value>) {
    let mut budget = string_constraints::MatchBudget::new();
    let mut active_list = Vec::new();
    let mut out = serde_json::Map::new();
    for field in &form.fields {
        if !active(field, &out) {
            continue;
        }
        active_list.push(field);
        let Some(key) = field["key"].as_str() else {
            continue;
        };
        let Some(d) = drafts.get(&(form.id.clone(), key.into())) else {
            continue;
        };
        let mut rejected_when = None;
        let result =
            validate_budgeted_with_deferred_inner(field, d, &mut budget, Some(&mut rejected_when))
                .map(|(value, _)| value);
        if let Some(v) = result
            .as_ref()
            .ok()
            .and_then(Option::as_ref)
            .or(rejected_when.as_ref())
        {
            out.insert(key.into(), v.clone());
        }
    }
    (active_list, out)
}
pub fn answer(form: &Form, drafts: &Drafts) -> Result<Value, ()> {
    answer_with_deferred(form, drafts).map(|(value, _)| value)
}

pub fn answer_with_deferred(
    form: &Form,
    drafts: &Drafts,
) -> Result<(Value, Vec<(String, Value)>), ()> {
    let mut budget = string_constraints::MatchBudget::new();
    if !supported_budgeted(form, &mut budget) {
        return Err(());
    }
    let mut out = serde_json::Map::new();
    let mut deferred = Vec::new();
    for field in &form.fields {
        if !active(field, &out) {
            continue;
        }
        let key = field["key"].as_str().ok_or(())?;
        let d = drafts.get(&(form.id.clone(), key.into())).ok_or(())?;
        let (value, is_deferred) =
            validate_budgeted_with_deferred(field, d, &mut budget).map_err(|_| ())?;
        if let Some(value) = value {
            if is_deferred {
                deferred.push((key.to_string(), value.clone()));
            }
            out.insert(key.into(), value);
        }
    }
    Ok((Value::Object(out), deferred))
}
