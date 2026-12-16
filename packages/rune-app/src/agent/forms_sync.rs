use super::{
    PendingDeferredSubmission, PendingFieldRejection, PendingJob, Ui, record_dir_coverage,
};
use crate::{
    agent_api::{Form, FormOwner, FormsSnapshot, Permission, PermissionDiff},
    agent_forms,
};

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
    pub(super) fn form_owner_departed(&mut self, session: String) {
        let stamp = self.forms_lane.observation();
        let departures = &mut self.forms_lane.local_departures;
        if departures.len() < 512 || departures.contains_key(&session) {
            departures.insert(session.clone(), stamp);
        }
        self.external_form_ids.remove(&session);
        self.external_observations
            .retain(|(form, _), (sid, _, _)| !*form || sid != &session);
        self.forms
            .retain(|f| !matches!(&f.owner,FormOwner::OtherSession(sid) if sid==&session));
        self.external_requests_rev = self.external_requests_rev.wrapping_add(1).max(1);
        self.reconcile_form_owner = None;
        self.forms_lane.reconciling = false;
        self.forms_lane.trailing = true;
        self.reconcile_selected();
        self.sync_error();
    }

    pub(super) fn dispatch_forms_read(&mut self, generation: u64) {
        let started = codenomad_client::stream::pending_observation();
        let job = match self
            .forms_lane
            .reconciling
            .then_some(self.reconcile_form_owner.as_ref())
            .flatten()
        {
            Some((_, owner)) => PendingJob::ReconcileFormOwner(owner.clone(), generation),
            None => PendingJob::Read(generation),
        };
        match self.handle.forms.try_send(job) {
            Ok(()) => {
                self.forms_lane.reading = true;
                if generation == self.forms_lane.generation {
                    self.forms_lane.trailing = false;
                }
                self.forms_lane.started = started;
                self.forms_lane.hint_during_job = false;
            }
            Err(error) if error.is_full() => {
                self.forms_lane.trailing = true;
            }
            Err(_) => {}
        }
    }
    pub(super) fn reset_forms_followup(&mut self) {
        self.forms_followup_pending = false;
        self.forms_followup_attempts = 0;
        self.forms_followup_stalls = 0;
        self.forms_followup_seen_dirs.clear();
        self.forms_followup_at = None;
    }

    pub(super) fn dispatch_session_forms_read(&mut self, generation: u64) {
        let Some(tx) = &self.handle.session_forms else {
            return;
        };
        if self.session_forms_reading || self.forms_lane.busy || self.forms_mutation_reading {
            self.session_forms_trailing = true;
            return;
        }
        let started = codenomad_client::stream::pending_observation();
        match tx.try_send(generation) {
            Ok(()) => {
                self.session_forms_reading = true;
                if generation == self.forms_lane.generation {
                    self.session_forms_trailing = false;
                }
                self.session_forms_started = started;
                self.forms_lane.hint_during_job = false;
            }
            Err(error) if error.is_full() => {
                self.session_forms_trailing = true;
            }
            Err(_) => {}
        }
    }

    pub(crate) fn refresh_forms(&mut self) {
        if self.scope_missing {
            return;
        }
        self.reset_forms_followup();
        let generation = self.forms_lane.bump();
        self.attention.invalidate_kind(1);
        self.dispatch_session_forms_read(generation);
        self.queue_forms_read(generation);
    }

    pub(crate) fn refresh_external_requests(&mut self) {
        if !self.scope_missing {
            self.reset_forms_followup();
            self.queue_forms_read(self.forms_lane.generation);
        }
    }

    pub(crate) fn poll_forms_followup(&mut self, now: f64, tx: &mut rune::Tx) {
        const MAX_GLOBAL_FORMS_FOLLOWUPS: u16 = 256;
        const MAX_GLOBAL_FORMS_STALLS: u8 = 4;
        const PROGRESS_DELAY_SECS: f64 = 0.5;
        const STALL_BASE_DELAY_SECS: f64 = 2.0;
        const MAX_DELAY_SECS: f64 = 30.0;
        if self.scope_missing
            || !self.online
            || !self.forms_followup_pending
            || self.forms_followup_attempts >= MAX_GLOBAL_FORMS_FOLLOWUPS
            || self.forms_followup_stalls > MAX_GLOBAL_FORMS_STALLS
            || self.forms_lane.reading
            || self.forms_lane.busy
            || self.forms_mutation_reading
            || self.forms_lane.trailing
        {
            return;
        }
        let delay = if self.forms_followup_stalls == 0 {
            PROGRESS_DELAY_SECS
        } else {
            (STALL_BASE_DELAY_SECS
                * (1u32 << self.forms_followup_stalls.saturating_sub(1).min(4)) as f64)
                .min(MAX_DELAY_SECS)
        };
        let retry_at = *self.forms_followup_at.get_or_insert(now + delay);
        if now < retry_at {
            tx.wake_at(retry_at);
            return;
        }
        self.forms_followup_pending = false;
        self.forms_followup_at = None;
        self.forms_followup_attempts = self.forms_followup_attempts.saturating_add(1);
        self.dispatch_forms_read(self.forms_lane.generation);
    }

    pub(super) fn queue_forms_read(&mut self, generation: u64) {
        if self.forms_lane.reading || self.forms_lane.busy || self.forms_mutation_reading {
            self.forms_lane.trailing = true;
            return;
        }
        self.dispatch_forms_read(generation);
    }

    pub(super) fn apply_forms(&mut self, forms: Option<FormsSnapshot>, settled_id: Option<&str>) {
        self.apply_forms_with_authority(forms, settled_id, true);
    }

    pub(super) fn apply_forms_with_authority(
        &mut self,
        forms: Option<FormsSnapshot>,
        settled_id: Option<&str>,
        session_authoritative: bool,
    ) {
        if let Some(id) = settled_id {
            self.forget_pending_request(true, id);
        }
        let current_requests = if session_authoritative {
            !std::mem::take(&mut self.forms_lane.hint_during_job)
        } else {
            false
        };
        if session_authoritative {
            self.forms_lane.known = forms.is_some();
        }
        self.external_permissions_complete = forms
            .as_ref()
            .is_some_and(|s| s.external_permissions_known && s.external_permissions_complete);
        self.sync_pending_known();
        if let Some(mut snapshot) = forms {
            let rev = self.forms_lane.observation();
            self.external_requests_rev = self.external_requests_rev.wrapping_add(1).max(1);
            if session_authoritative {
                self.confirmed_forms_generation = self.forms_lane.generation;
                self.own_forms_rev = rev;
            }
            let ext_known = snapshot.external_permissions_known;
            let ext_complete = snapshot.external_permissions_complete;
            let global_complete = snapshot.global_complete;
            let scanned_dirs = snapshot.scanned_global_directories.clone();
            let scanned_other_sessions = snapshot.scanned_other_sessions.clone();
            let attempted_dirs = if global_complete {
                Vec::new()
            } else {
                std::mem::take(&mut snapshot.attempted_global_directories)
            };
            for (req_id, dir) in std::mem::take(&mut snapshot.external_item_directories) {
                if self.external_request_dirs.len() < 4096
                    || self.external_request_dirs.contains_key(&req_id)
                {
                    self.external_request_dirs.insert(req_id, dir);
                }
            }
            let ext_perms = std::mem::take(&mut snapshot.external_permissions);
            snapshot
                .forms
                .retain(|f| !self.settled_requests.contains(true, &f.id));
            // Retire missing drafts by owner before the dock cap can hide a live form.
            let present: std::collections::HashSet<_> =
                snapshot.forms.iter().map(|form| &form.id).collect();
            self.drafts.retain(|(id, _), draft| {
                present.contains(id)
                    || match draft.owner.as_ref() {
                        FormOwner::Session => !session_authoritative,
                        FormOwner::OtherSession(sid)
                            if !self.external_request_dirs.contains_key(id) =>
                        {
                            !snapshot.scanned_other_sessions.contains(sid)
                        }
                        owner => !snapshot.covers_owner(owner, self.external_request_dirs.get(id)),
                    }
            });
            // Update the uncapped authoritative external-form ID index BEFORE applying the
            // 128-row dock display limit so badge pruning is independent of dock truncation and
            // of whether SessionForms or GlobalForms finishes first.
            if global_complete || !scanned_other_sessions.is_empty() || !scanned_dirs.is_empty() {
                let ext_dirs = &self.external_request_dirs;
                self.external_form_ids.retain(|sid, ids| {
                    let owner = FormOwner::OtherSession(sid.clone());
                    ids.retain(|fid| !snapshot.covers_owner(&owner, ext_dirs.get(fid)));
                    !ids.is_empty()
                });
            }
            let own_session = self.session_id().to_owned();
            for form in &snapshot.forms {
                let sid = match &form.owner {
                    FormOwner::OtherSession(sid) if !sid.is_empty() && sid != &own_session => {
                        sid.as_str()
                    }
                    FormOwner::Global(Some(location)) if !location.directory.is_empty() => {
                        if self.external_request_dirs.len() >= 4096
                            && !self.external_request_dirs.contains_key(&form.id)
                        {
                            continue;
                        }
                        self.external_request_dirs
                            .insert(form.id.clone(), location.directory.clone());
                        // Session lists skip the empty owner. Only the project uses these IDs.
                        ""
                    }
                    _ => continue,
                };
                self.external_form_ids
                    .entry(sid.into())
                    .or_default()
                    .insert(form.id.clone());
                self.external_observations.insert(
                    (true, form.id.clone()),
                    (sid.into(), rev, self.external_requests_rev),
                );
            }
            self.external_form_ids_known = true;

            if !session_authoritative {
                let mut merged_forms: Vec<Form> = self
                    .forms
                    .iter()
                    .filter(|f| {
                        matches!(f.owner, crate::agent_api::FormOwner::Session)
                            && !self.settled_requests.contains(true, &f.id)
                    })
                    .cloned()
                    .collect();
                let mut seen: std::collections::HashSet<String> =
                    merged_forms.iter().map(|f| f.id.clone()).collect();
                for form in snapshot.forms {
                    if matches!(form.owner, crate::agent_api::FormOwner::Session) {
                        continue;
                    }
                    if merged_forms.len() >= 128 {
                        break;
                    }
                    if seen.insert(form.id.clone()) {
                        merged_forms.push(form);
                    }
                }
                snapshot.forms = merged_forms;
            } else {
                snapshot.forms.truncate(128);
            }
            let merged =
                snapshot.merge_prior_with_dirs(&self.forms, None, &self.external_request_dirs);
            if session_authoritative && self.online {
                self.attention.observe_kind(
                    1,
                    merged
                        .iter()
                        .filter(|f| matches!(f.owner, crate::agent_api::FormOwner::Session))
                        .map(|f| f.id.clone()),
                    current_requests,
                );
            }
            self.forms = merged;
            agent_forms::seed_with_coverage(&self.forms, &mut self.drafts, false);
            // Live events can originate outside the inventory, even after a complete sweep.
            const MAX_TRACKED_SCANNED_DIRS: usize = 4096;
            let complete_coverage = || {
                scanned_dirs
                    .iter()
                    .take(MAX_TRACKED_SCANNED_DIRS)
                    .cloned()
                    .map(|dir| (dir, rev))
                    .collect()
            };
            if global_complete {
                self.forms_complete_rev = rev;
                self.forms_dir_coverage = complete_coverage();
                self.forms_session_coverage.clear();
                self.reset_forms_followup();
            } else {
                const MAX_GLOBAL_FORMS_FOLLOWUPS: u16 = 256;
                const MAX_GLOBAL_FORMS_STALLS: u8 = 4;
                for dir in &scanned_dirs {
                    record_dir_coverage(&mut self.forms_dir_coverage, dir, rev);
                }
                for sid in &scanned_other_sessions {
                    self.forms_lane.local_departures.remove(sid);
                    if self.forms_session_coverage.len() < 512
                        || self.forms_session_coverage.contains_key(sid)
                    {
                        self.forms_session_coverage
                            .entry(sid.clone())
                            .and_modify(|stamp| *stamp = (*stamp).max(rev))
                            .or_insert(rev);
                    }
                }
                let mut newly_covered = 0usize;
                for dir in scanned_dirs.iter().chain(attempted_dirs.iter()) {
                    if self.forms_followup_seen_dirs.len() >= MAX_TRACKED_SCANNED_DIRS {
                        break;
                    }
                    if self.forms_followup_seen_dirs.insert(dir.clone()) {
                        newly_covered += 1;
                    }
                }
                if newly_covered > 0 {
                    self.forms_followup_stalls = 0;
                } else {
                    self.forms_followup_stalls = self.forms_followup_stalls.saturating_add(1);
                }
                if self.forms_followup_stalls <= MAX_GLOBAL_FORMS_STALLS
                    && self.forms_followup_attempts < MAX_GLOBAL_FORMS_FOLLOWUPS
                {
                    self.forms_followup_pending = true;
                    self.forms_followup_at = None;
                } else {
                    self.forms_followup_pending = false;
                    self.forms_followup_at = None;
                }
            }
            if ext_known {
                if ext_complete {
                    self.external_permissions_complete_rev = rev;
                    self.external_perms_dir_coverage = complete_coverage();
                } else {
                    for dir in &scanned_dirs {
                        record_dir_coverage(&mut self.external_perms_dir_coverage, dir, rev);
                    }
                }
                let ext_dirs = &self.external_request_dirs;
                let covered = |id: &String| {
                    ext_dirs.get(id).map_or(ext_complete, |dir| {
                        scanned_dirs
                            .iter()
                            .any(|d| codenomad_client::same_server_path(d, dir))
                    })
                };
                self.external_permission_ids.retain(|_, ids| {
                    ids.retain(|id| !covered(id));
                    !ids.is_empty()
                });
                // Update the uncapped authoritative external-permission ID index BEFORE applying
                // the 128-row dock display limit so badge pruning stays independent of dock
                // truncation across partial worktree scans.
                for perm in &ext_perms {
                    if self.settled_requests.contains(false, &perm.id) {
                        continue;
                    }
                    let sid = perm.target_session(&own_session);
                    if !sid.is_empty() && sid != own_session.as_str() {
                        self.external_permission_ids
                            .entry(sid.to_owned())
                            .or_default()
                            .insert(perm.id.clone());
                        self.external_observations.insert(
                            (false, perm.id.clone()),
                            (sid.to_owned(), rev, self.external_requests_rev),
                        );
                    }
                }
                self.external_permission_ids_known = true;
                self.reasons.retain(|id, _| {
                    self.restored_reason_owners.get(id).is_none_or(|sid| {
                        sid == &own_session
                            || !ext_dirs.contains_key(id)
                            || !covered(id)
                            || self
                                .external_permission_ids
                                .get(sid)
                                .is_some_and(|ids| ids.contains(id))
                    })
                });
                let loaded_detail = self.permission_detail_loaded.as_deref().and_then(|id| {
                    self.permissions
                        .iter()
                        .find(|p| {
                            p.id == id
                                && !self.is_own_permission(p)
                                && p.diff != Some(PermissionDiff::Deferred)
                        })
                        .cloned()
                });
                let mut combined: Vec<Permission> = self
                    .permissions
                    .iter()
                    .filter(|p| self.is_own_permission(p))
                    .cloned()
                    .collect();
                let mut seen: std::collections::HashSet<String> =
                    combined.iter().map(|p| p.id.clone()).collect();
                let limit = combined.len() + 128;
                for mut perm in ext_perms {
                    if self.settled_requests.contains(false, &perm.id) {
                        continue;
                    }
                    if let Some(ref loaded) = loaded_detail
                        && perm.id == loaded.id
                        && perm.diff == Some(PermissionDiff::Deferred)
                    {
                        perm.diff = loaded.diff.clone();
                        perm.supported &= loaded.supported;
                    }
                    if seen.insert(perm.id.clone()) {
                        combined.push(perm);
                    }
                }
                for existing in &self.permissions {
                    if self.is_own_permission(existing) || seen.contains(&existing.id) {
                        continue;
                    }
                    if covered(&existing.id) {
                        self.reasons.remove(&existing.id);
                    } else if combined.len() < limit && seen.insert(existing.id.clone()) {
                        combined.push(existing.clone());
                    }
                }
                if let Some(loaded_id) = &self.permission_detail_loaded
                    && !combined.iter().any(|p| p.id == *loaded_id)
                {
                    self.permission_detail_loaded = None;
                }
                self.permission_detail_failed = None;
                self.permissions = combined;
                self.sync_permission_aux_state();
            }
            self.external_observations
                .retain(|(form, id), (sid, _, _)| {
                    let index = if *form {
                        &self.external_form_ids
                    } else {
                        &self.external_permission_ids
                    };
                    index.get(sid).is_some_and(|ids| ids.contains(id))
                });
            if (global_complete && (!ext_known || ext_complete))
                || self.external_request_dirs.len() > 2048
            {
                self.external_request_dirs.retain(|id, _| {
                    self.forms.iter().any(|f| f.id == *id)
                        || self.drafts.keys().any(|(form, _)| form == id)
                        || self.reasons.contains_key(id)
                        || self.permissions.iter().any(|p| p.id == *id)
                        || self.external_form_ids.values().any(|ids| ids.contains(id))
                        || self
                            .external_permission_ids
                            .values()
                            .any(|ids| ids.contains(id))
                });
            }
            if let Some(rejection) = self.pending_field_rejection.take() {
                if self
                    .forms
                    .iter()
                    .any(|f| f.id == rejection.form_id && f.fields == rejection.submitted_fields)
                {
                    for (field_key, submitted_value) in rejection.to_mark {
                        if let Some(field_schema) = rejection
                            .submitted_fields
                            .iter()
                            .find(|f| f["key"].as_str() == Some(field_key.as_str()))
                            && let Some(draft) =
                                self.drafts.get_mut(&(rejection.form_id.clone(), field_key))
                        {
                            draft.set_server_rejected(field_schema.clone(), submitted_value);
                        }
                    }
                } else {
                    for (field_key, submitted_value) in rejection.to_mark {
                        if let Some(draft) =
                            self.drafts.get_mut(&(rejection.form_id.clone(), field_key))
                            && draft.server_rejected_value.as_ref() == Some(&submitted_value)
                        {
                            draft.clear_server_rejected();
                        }
                    }
                }
            }
        }
        self.reconcile_selected();
        self.reconcile_mission_question(
            true,
            session_authoritative && current_requests && self.forms_lane.known,
        );
    }

    pub(super) fn snapshot_covers_reconcile_form(&self, snapshot: &FormsSnapshot) -> bool {
        let Some((form_id, owner)) = self.reconcile_form_owner.as_ref() else {
            return true;
        };
        snapshot.covers_owner(owner, self.external_request_dirs.get(form_id))
    }

    pub(super) fn handle_act_form_outcome(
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

    pub(super) fn handle_act_form_snapshot(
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

#[test]
fn edited_answer_survives_a_sweep_that_omits_its_worktree() {
    let mut agent = Ui::new(super::Handle::test_for_session("own"));
    let mut live = FormsSnapshot::complete(vec![Form {
        id: "q".into(),
        title: "Q".into(),
        fields: vec![serde_json::json!({"key":"note","type":"string"})],
        tool: None,
        infer_websearch: false,
        owner: FormOwner::Global(Some(crate::agent_api::FormLocation {
            directory: "/wt/sub".into(),
            workspace_id: None,
        })),
    }]);
    live.scanned_global_directories.push("/wt/sub".into());
    agent.apply_forms_with_authority(Some(live.clone()), None, false);
    let key = ("q".into(), "note".into());
    agent
        .drafts
        .get_mut(&key)
        .unwrap()
        .edit
        .insert("unfinished");
    let mut other = FormsSnapshot::complete(vec![]);
    other.scanned_global_directories.push("/repo/sub".into());
    agent.apply_forms_with_authority(Some(other), None, false);
    assert!(agent.navigation_blocked());
    agent.apply_forms_with_authority(Some(live.clone()), None, false);
    assert_eq!(agent.drafts[&key].edit.text, "unfinished");
    live.forms.clear();
    agent.apply_forms_with_authority(Some(live), None, false);
    assert!(!agent.navigation_blocked());
}

#[test]
fn older_first_project_read_retries_once_for_all_unverified_rows() {
    let mut handle = super::Handle::test_for_session("own");
    let (tx, requests) = codenomad_client::bounded(4);
    let (out, results) = codenomad_client::bounded(4);
    handle.forms = tx;
    handle.results = results;
    let mut agent = Ui::new(handle);
    agent.online = true;
    let mut tracker = crate::workspace::Tracker::default();
    let mut other = Ui::new(super::Handle::test_for_session("other"));
    let mut scan = FormsSnapshot::complete(vec![]);
    scan.scanned_global_directories.push("/other".into());
    scan.external_permissions_known = true;
    scan.external_permissions_complete = true;
    for _ in 0..16 {
        other.apply_forms_with_authority(Some(scan.clone()), None, false);
        tracker.reconcile_agent_pending(&other, 1., false);
    }
    scan.scanned_global_directories = vec!["/repo".into()];
    for id in ["q", "r"] {
        scan.forms.push(Form {
            id: id.into(),
            owner: FormOwner::OtherSession("child".into()),
            title: id.into(),
            fields: vec![],
            tool: None,
            infer_websearch: false,
        });
        scan.external_item_directories
            .push((id.into(), "/repo".into()));
    }
    for tick in [2., 3.] {
        let PendingJob::Read(generation) = requests.try_recv().unwrap() else {
            panic!("expected project read")
        };
        assert!(
            out.try_send(super::Result::GlobalForms(scan.clone(), generation))
                .is_ok()
        );
        agent.poll();
        tracker.reconcile_agent_pending(&agent, tick, false);
        agent.poll();
    }
    assert!(tracker.row_status("child", 3., false).is_some());
    assert!(requests.try_recv().is_err());
}

#[test]
fn partial_read_dates_new_rows_without_renewing_retained_ones() {
    use crate::workspace::{SessionRowStatus, Tracker};
    let mut agent = Ui::new(super::Handle::test_for_session("own"));
    let mut tracker = Tracker::default();
    let mut empty = FormsSnapshot::complete(vec![]);
    empty.scanned_global_directories.push("/repo".into());
    agent.apply_forms_with_authority(Some(empty.clone()), None, false);
    tracker.reconcile_agent_pending(&agent, 1.0, false);
    let mut partial = FormsSnapshot::complete(vec![Form {
        id: "q".into(),
        owner: FormOwner::OtherSession("s".into()),
        title: "Q".into(),
        fields: vec![],
        tool: None,
        infer_websearch: false,
    }]);
    partial.global_complete = false;
    partial
        .external_item_directories
        .push(("q".into(), "/repo".into()));
    agent.apply_forms_with_authority(Some(partial), None, false);
    tracker.reconcile_agent_pending(&agent, 2.0, false);
    assert_eq!(
        tracker.row_status("s", 2.0, false),
        Some(SessionRowStatus::NeedsInput)
    );
    let mut fresh = Ui::new(super::Handle::test_for_session("own"));
    fresh.apply_forms_with_authority(Some(empty.clone()), None, false);
    tracker.reconcile_agent_pending(&fresh, 3.0, false);
    empty.global_complete = false;
    empty.scanned_global_directories = vec!["/other".into()];
    agent.apply_forms_with_authority(Some(empty), None, false);
    tracker.reconcile_agent_pending(&agent, 4.0, false);
    assert_eq!(tracker.row_status("s", 4.0, false), None);
}

#[test]
fn complete_scan_and_confirmed_answers_retire_only_their_own_requests() {
    use crate::workspace::{SessionRowStatus, Tracker};
    let mut tracker = Tracker::default();
    for (id, dir) in [("root", "/parent"), ("sub", "/parent/sub")] {
        tracker.observe_permission_asked(id, format!("p{id}"), None, 1.0, false);
        tracker.observe_form_created(id, format!("q{id}"), None, 1.0, false);
        tracker.record_request_dir(false, &format!("p{id}"), dir);
        tracker.record_request_dir(true, &format!("q{id}"), dir);
    }
    let mut agent = Ui::new(super::Handle::test_for_session("own"));
    let mut scan = FormsSnapshot::complete(vec![]);
    scan.scanned_global_directories.push("/parent".into());
    scan.external_permissions_known = true;
    scan.external_permissions_complete = true;
    agent.apply_forms_with_authority(Some(scan), None, false);
    tracker.reconcile_agent_pending(&agent, 2.0, false);
    assert_eq!(tracker.row_status("root", 2.0, false), None);
    assert_eq!(
        tracker.row_status("sub", 2.0, false),
        Some(SessionRowStatus::NeedsPermission)
    );
    agent.resolve_external_request(false, "psub");
    tracker.reconcile_agent_pending(&agent, 3.0, false);
    assert_eq!(
        tracker.row_status("sub", 3.0, false),
        Some(SessionRowStatus::NeedsInput)
    );
    agent.resolve_external_request(true, "qsub");
    tracker.reconcile_agent_pending(&agent, 4.0, false);
    assert_eq!(tracker.row_status("sub", 4.0, false), None);
}
