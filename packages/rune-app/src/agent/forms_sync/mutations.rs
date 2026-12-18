use super::super::{PendingDeferredSubmission, PendingFieldRejection, Ui};
use crate::agent_api::FormsSnapshot;

fn extract_field_key_from_message(message: &str, valid_keys: &[&str]) -> Option<String> {
    // OpenCode form validation messages end with `: <field_key>` (e.g.
    // `Form field does not match pattern: code` or `...: code.`). Match only the exact key
    // after `: ` without stripping punctuation or whitespace.
    let mut search = message;
    let mut matched: Option<&str> = None;
    while let Some((_, tail)) = search.split_once(": ") {
        if let Some(&key) = valid_keys.iter().find(|&&k| k == tail)
            && matched.is_none_or(|prev| key.len() > prev.len())
        {
            matched = Some(key);
        }
        search = tail;
    }
    matched.map(str::to_string)
}

fn collect_structured_field_keys(
    value: &serde_json::Value,
    valid_keys: &[&str],
    out: &mut Vec<String>,
) {
    fn push_key(raw: &str, valid_keys: &[&str], out: &mut Vec<String>) {
        if valid_keys.contains(&raw) && !out.iter().any(|existing| existing == raw) {
            out.push(raw.to_string());
        }
    }
    if let Some(obj) = value.as_object() {
        for prop in ["field", "key"] {
            if let Some(k) = obj.get(prop).and_then(serde_json::Value::as_str) {
                push_key(k, valid_keys, out);
            }
        }
        if let Some(path) = obj.get("path").and_then(serde_json::Value::as_array)
            && let Some(last) = path.last().and_then(serde_json::Value::as_str)
        {
            push_key(last, valid_keys, out);
        }
        for map_key in ["fields", "fieldErrors"] {
            if let Some(map) = obj.get(map_key).and_then(serde_json::Value::as_object) {
                for k in map.keys() {
                    push_key(k, valid_keys, out);
                }
            }
        }
        for arr_key in ["issues", "errors", "details"] {
            if let Some(arr) = obj.get(arr_key).and_then(serde_json::Value::as_array) {
                for item in arr {
                    collect_structured_field_keys(item, valid_keys, out);
                }
            }
        }
        for nested in ["error", "data"] {
            if let Some(child) = obj.get(nested) {
                if child.is_object() {
                    collect_structured_field_keys(child, valid_keys, out);
                } else if let Some(msg) = child.as_str()
                    && let Some(k) = extract_field_key_from_message(msg, valid_keys)
                {
                    push_key(&k, valid_keys, out);
                }
            }
        }
        if let Some(msg) = obj.get("message").and_then(serde_json::Value::as_str)
            && let Some(k) = extract_field_key_from_message(msg, valid_keys)
        {
            push_key(&k, valid_keys, out);
        }
    }
}

fn extract_rejected_field_keys(body: &str, valid_keys: &[&str]) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(json) = serde_json::from_str::<serde_json::Value>(body) {
        collect_structured_field_keys(&json, valid_keys, &mut out);
        if !out.is_empty() {
            return out;
        }
        if let Some(s) = json.as_str()
            && let Some(k) = extract_field_key_from_message(s, valid_keys)
        {
            out.push(k);
            return out;
        }
        return out;
    }
    if let Some(k) = extract_field_key_from_message(body, valid_keys) {
        out.push(k);
    }
    out
}

impl Ui {
    pub(in crate::agent) fn snapshot_covers_reconcile_form(
        &self,
        snapshot: &FormsSnapshot,
    ) -> bool {
        let Some((form_id, owner)) = self.reconcile_form_owner.as_ref() else {
            return true;
        };
        snapshot.covers_owner(owner, self.external_request_dirs.get(form_id))
    }

    pub(in crate::agent) fn handle_act_form_outcome(
        &mut self,
        outcome: crate::agent_api::FormReplyOutcome,
        generation: u64,
        reconcile_in_background: bool,
    ) {
        self.forms_lane.busy = false;
        self.clear_form_editor_focus();
        let submitted_deferred = self.pending_deferred_submission.take();
        let settled_id = self.pending_form_mutation_id.take();
        let mutation_owner = self.pending_form_mutation_owner.take();
        let ok = matches!(outcome, crate::agent_api::FormReplyOutcome::Ok);
        if self.scope_missing {
            self.forms_lane.reconciling = false;
            self.forms_mutation_reading = false;
            self.reconcile_form_owner = None;
            self.pending_field_rejection = None;
            return;
        }
        if ok && reconcile_in_background {
            if let Some(id) = settled_id.as_deref() {
                self.forget_pending_request(true, id);
                self.reconcile_selected();
            }
            self.forms_lane.error = false;
            self.forms_lane.reconciling = false;
            self.forms_mutation_reading = false;
            self.reconcile_form_owner = None;
            if generation == self.forms_lane.generation {
                self.confirmed_forms_generation = self.forms_lane.generation;
            }
            self.sync_error();
            self.dispatch_session_forms_read(self.forms_lane.generation);
            self.queue_forms_read(self.forms_lane.generation);
            return;
        }
        if let crate::agent_api::FormReplyOutcome::ValidationRejected(ref detail) = outcome
            && let Some(submitted) = submitted_deferred
        {
            let PendingDeferredSubmission {
                form_id,
                submitted_fields,
                deferred_fields,
            } = *submitted;
            let all_keys: Vec<&str> = submitted_fields
                .iter()
                .filter_map(|f| f["key"].as_str())
                .collect();
            let rejected_keys = detail
                .as_deref()
                .map(|body| extract_rejected_field_keys(body, &all_keys))
                .unwrap_or_default();
            let to_mark: Vec<(String, serde_json::Value)> = if !rejected_keys.is_empty() {
                deferred_fields
                    .into_iter()
                    .filter(|(k, _)| rejected_keys.iter().any(|r| r == k))
                    .collect()
            } else {
                Vec::new()
            };
            if !to_mark.is_empty() {
                if self
                    .forms
                    .iter()
                    .any(|f| f.id == form_id && f.fields == submitted_fields)
                {
                    for (field_key, submitted_value) in &to_mark {
                        if let Some(field_schema) = submitted_fields
                            .iter()
                            .find(|f| f["key"].as_str() == Some(field_key.as_str()))
                            && let Some(draft) =
                                self.drafts.get_mut(&(form_id.clone(), field_key.clone()))
                        {
                            draft
                                .set_server_rejected(field_schema.clone(), submitted_value.clone());
                        }
                    }
                }
                self.pending_field_rejection = Some(Box::new(PendingFieldRejection {
                    form_id,
                    submitted_fields,
                    to_mark,
                }));
            }
        }
        self.forms_lane.error = !ok;
        self.forms_lane.reconciling = true;
        self.forms_mutation_reading = reconcile_in_background;
        self.reconcile_form_owner = match (settled_id, mutation_owner) {
            (Some(id), Some(owner))
                if !ok && !matches!(owner, crate::agent_api::FormOwner::Session) =>
            {
                Some((id, owner))
            }
            _ => None,
        };
        self.sync_error();
    }

    pub(in crate::agent) fn handle_act_form_snapshot(
        &mut self,
        forms: Option<FormsSnapshot>,
        settled_id: Option<&str>,
        generation: u64,
    ) {
        self.forms_mutation_reading = false;
        if self.scope_missing {
            self.forms_lane.reconciling = false;
            self.reconcile_form_owner = None;
            return;
        }
        let fresh = generation == self.forms_lane.generation;
        self.forms_lane.error |= fresh && forms.is_none();
        if fresh && forms.is_some() {
            self.forms_lane.settle_read(true);
        }
        self.sync_error();
        if fresh {
            if let Some(ref snapshot) = forms
                && self.snapshot_covers_reconcile_form(snapshot)
            {
                self.reconcile_form_owner = None;
                self.forms_lane.reconciling = false;
            } else {
                self.forms_lane.reconciling = true;
            }
            self.apply_forms(forms, settled_id);
        } else {
            if let Some(id) = settled_id {
                self.forget_pending_request(true, id);
            }
            self.forms_lane.reconciling = true;
            self.forms_lane.trailing = true;
        }
    }
}
