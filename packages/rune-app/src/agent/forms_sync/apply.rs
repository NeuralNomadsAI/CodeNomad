use super::super::{Ui, record_dir_coverage};
use crate::{
    agent_api::{Form, FormOwner, FormsSnapshot, Permission, PermissionDiff},
    agent_forms,
};

impl Ui {
    pub(in crate::agent) fn apply_forms(
        &mut self,
        forms: Option<FormsSnapshot>,
        settled_id: Option<&str>,
    ) {
        self.apply_forms_with_authority(forms, settled_id, true);
    }

    pub(in crate::agent) fn apply_forms_with_authority(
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
}
