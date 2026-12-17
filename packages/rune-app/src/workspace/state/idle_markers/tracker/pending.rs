use super::super::Tracker;

impl Tracker {
    pub(crate) fn observe_permission_asked(
        &mut self,
        session_id: &str,
        request_id: String,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        self.add_pending(
            false,
            session_id,
            request_id,
            known_parent,
            now,
            keep_unseen_subagent_idle_status,
        );
    }

    pub(crate) fn record_request_dir(&mut self, form: bool, request_id: &str, dir: &str) {
        let key = (form, request_id.to_owned());
        if self.request_dirs.len() < 4096 || self.request_dirs.contains_key(&key) {
            self.request_dirs.insert(key, dir.to_owned());
        }
    }

    pub(in crate::workspace::state::idle_markers) fn add_pending(
        &mut self,
        form: bool,
        session_id: &str,
        request_id: String,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen: bool,
    ) {
        if self.settled_requests.contains(form, &request_id) {
            return;
        }
        if !self.ensure_capacity(session_id, now, keep_unseen) {
            return;
        }
        if let Some(parent) = known_parent {
            self.set_known_parent(session_id, parent.map(str::to_owned));
        }
        let entry = self.sessions.entry(session_id.to_owned()).or_default();
        if entry.pending_forms.is_empty() && entry.pending_permissions.is_empty() {
            entry.inherited_pending = false;
        }
        let pending = if form {
            &mut entry.pending_forms
        } else {
            &mut entry.pending_permissions
        };
        // The visible page (128) can be disjoint from previously observed pending IDs.
        const MAX_PENDING_IDS: usize = 1024;
        let inserted = pending.len() < MAX_PENDING_IDS && !pending.contains_key(&request_id);
        if inserted {
            pending.insert(request_id, 0);
            self.pending_changed = true;
        }
        let cleared_idle = entry.idle_since.take().is_some();
        if !entry.parent_known {
            self.queue_parent_lookup(session_id);
        }
        if inserted || cleared_idle {
            self.bump_status_version();
        }
    }

    pub(in crate::workspace::state) fn observe_permission_replied(
        &mut self,
        session_id: &str,
        request_id: &str,
    ) {
        self.retired_requests.push((false, request_id.into()));
        self.settled_requests.record(false, request_id);
        self.deferred_requests.remove(&(false, request_id.into()));
        self.request_dirs.remove(&(false, request_id.to_owned()));
        if let Some(entry) = self.sessions.get_mut(session_id)
            && entry.pending_permissions.remove(request_id).is_some()
        {
            self.bump_status_version();
        }
    }

    pub(crate) fn observe_form_created(
        &mut self,
        session_id: &str,
        form_id: String,
        known_parent: Option<Option<&str>>,
        now: f64,
        keep_unseen_subagent_idle_status: bool,
    ) {
        self.add_pending(
            true,
            session_id,
            form_id,
            known_parent,
            now,
            keep_unseen_subagent_idle_status,
        );
    }

    pub(in crate::workspace::state) fn observe_form_resolved(
        &mut self,
        session_id: &str,
        form_id: &str,
    ) {
        self.retired_requests.push((true, form_id.into()));
        self.settled_requests.record(true, form_id);
        self.deferred_requests.remove(&(true, form_id.into()));
        self.request_dirs.remove(&(true, form_id.to_owned()));
        if let Some(entry) = self.sessions.get_mut(session_id)
            && entry.pending_forms.remove(form_id).is_some()
        {
            self.bump_status_version();
        }
    }

    pub(crate) fn stamp_pending_hint(
        &mut self,
        form: bool,
        session_id: &str,
        request_id: &str,
        observed: u64,
    ) {
        if let Some(marker) = self.sessions.get_mut(session_id) {
            let pending = if form {
                &mut marker.pending_forms
            } else {
                &mut marker.pending_permissions
            };
            if let Some(stamp) = pending.get_mut(request_id)
                && observed > *stamp
            {
                *stamp = observed;
                self.pending_changed = true;
            }
        }
    }
}
