use super::super::{MAX_TRACKED_SESSIONS, Tracker};
use super::PendingRead;
use std::collections::HashMap;
use std::sync::Arc;

impl Tracker {
    pub(super) fn publish_read(&mut self, read: PendingRead) -> bool {
        let read = Arc::new(read);
        let changed = self.apply_coverage(&read, true);
        if !read.directories.is_empty() || !read.sessions.is_empty() {
            self.pending_reads.push(read);
        }
        changed
    }

    pub(in crate::workspace::state::idle_markers) fn publish_deleted_queues(
        &mut self,
        session: &str,
        started_at: u64,
    ) {
        for form in [false, true] {
            self.publish_read(PendingRead {
                form,
                sessions: HashMap::from([(session.to_owned(), started_at)]),
                ..Default::default()
            });
        }
    }

    // Keep exact, dated evidence even when a competing read has yet to deliver its first
    // row. The same bounded snapshots are shared by all occurrences of the server.
    pub(in crate::workspace::state::idle_markers) fn superseded(
        &self,
        form: bool,
        sid: &str,
        id: &str,
        directory: Option<&str>,
        observed: u64,
    ) -> bool {
        let dir = directory.or_else(|| self.sessions.get(sid)?.directory.as_deref());
        self.recent_reads.empty[form as usize]
            .coverage(sid, id, dir, false)
            .is_some_and(|at| at >= observed)
            || self.recent_reads.reads.iter().rev().any(|read| {
                read.form == form
                    && read
                        .coverage(sid, id, dir, false)
                        .is_some_and(|at| at >= observed)
            })
    }

    pub(in crate::workspace::state::idle_markers) fn invalidate_pending_before(
        &mut self,
        stamp: u64,
    ) {
        if self
            .pending_hydration
            .as_ref()
            .is_some_and(|h| h.started_at < stamp)
        {
            self.pending_hydration = None;
            self.pending_hydration_needed = true;
        }
    }

    pub(in crate::workspace::state::idle_markers) fn apply_coverage(
        &mut self,
        read: &Arc<PendingRead>,
        local: bool,
    ) -> bool {
        self.deferred_requests.retain(|(form, id), request| {
            *form != read.form
                || read
                    .coverage(&request.session, id, Some(&request.directory), false)
                    .is_none_or(|stamp| stamp < request.observed)
        });
        if !read.directories.is_empty() || !read.sessions.is_empty() {
            let expired = self.recent_reads.remember(read);
            self.invalidate_pending_before(expired);
        }
        let mut changed = false;
        if read.form {
            let before = self.global_forms.len();
            self.global_forms.retain(|id, (dir, stamp)| {
                read.coverage("", id, Some(dir), local)
                    .is_none_or(|at| at < *stamp)
            });
            changed = before != self.global_forms.len();
        }
        for (sid, marker) in &mut self.sessions {
            let pending = if read.form {
                &mut marker.pending_forms
            } else {
                &mut marker.pending_permissions
            };
            pending.retain(|id, observed| {
                let key = (read.form, id.clone());
                let dir = self.request_dirs.get(&key).or(marker.directory.as_ref());
                if read
                    .coverage(sid, id, dir.map(String::as_str), local)
                    .is_none_or(|at| at < *observed)
                {
                    return true;
                }
                self.request_dirs.remove(&key);
                changed = true;
                false
            });
        }
        if changed {
            self.bump_status_version();
        }
        changed
    }

    pub(in crate::workspace::state::idle_markers) fn retire_request(
        &mut self,
        form: bool,
        id: &str,
    ) -> bool {
        self.settled_requests.record(form, id);
        self.deferred_requests.remove(&(form, id.into()));
        let mut removed = form && self.global_forms.remove(id).is_some();
        for marker in self.sessions.values_mut() {
            let pending = if form {
                &mut marker.pending_forms
            } else {
                &mut marker.pending_permissions
            };
            removed |= pending.remove(id).is_some();
        }
        if removed {
            self.request_dirs.remove(&(form, id.to_owned()));
            self.bump_status_version();
        }
        removed
    }

    pub(in crate::workspace::state::idle_markers) fn reconcile_request(
        &mut self,
        form: bool,
        sid: &str,
        id: &str,
        (directory, started_at): (Option<&str>, u64),
        now: f64,
        keep_unseen: bool,
    ) -> bool {
        if self.settled_requests.contains(form, id)
            || self.superseded(form, sid, id, directory, started_at)
        {
            return false;
        }
        if sid.is_empty() {
            let Some(dir) = directory.filter(|d| form && !d.is_empty()) else {
                return false;
            };
            if self.global_forms.get(id).map_or(
                self.global_forms.len() >= MAX_TRACKED_SESSIONS,
                |(_, stamp)| *stamp >= started_at,
            ) {
                return false;
            }
            self.global_forms
                .insert(id.into(), (dir.into(), started_at));
            self.pending_changed = true;
            self.bump_status_version();
            return true;
        }
        let observed = self
            .sessions
            .get(sid)
            .and_then(|marker| {
                if form {
                    marker.pending_forms.get(id)
                } else {
                    marker.pending_permissions.get(id)
                }
            })
            .copied();
        let before = self.status_version();
        if observed.is_none() {
            self.add_pending(form, sid, id.to_owned(), None, now, keep_unseen);
        }
        // A later partial scan uses this directory to decide which requests it can retire.
        if observed.is_none_or(|stamp| stamp <= started_at) {
            self.stamp_pending_hint(form, sid, id, started_at);
            if let Some(dir) = directory {
                self.record_request_dir(form, id, dir);
                self.set_directory_at(sid, dir, started_at);
            }
        }
        self.status_version() != before
    }

    pub(super) fn removed_since(&self, sid: &str, started_at: u64) -> bool {
        !self.sessions.contains_key(sid)
            && self
                .recent_activity
                .get(sid)
                .is_some_and(|&obs| obs > started_at)
    }
}
