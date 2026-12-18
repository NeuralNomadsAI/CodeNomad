use super::super::super::{
    Entry,
    catalogue::families::{exact_key, path_strictly_within, path_within_or_equal},
};
use super::super::{MAX_TRACKED_SESSIONS, Tracker};
use super::{DeferredRequest, PendingRead};
use std::sync::Arc;

pub(in crate::workspace::state::idle_markers) fn publish_deferred(
    target: &mut Entry,
    server: &str,
    now: f64,
    keep_unseen: bool,
) -> bool {
    let (Some(project), Some(root)) = (
        target.project.as_ref(),
        target.project_root().and_then(exact_key),
    ) else {
        return false;
    };
    let dirs = target
        .owned_directories
        .as_ref()
        .filter(|(id, _)| project.id == *id);
    let nested = |key: &(bool, String)| {
        path_strictly_within(key, &root)
            || dirs.is_some_and(|(_, paths)| paths.iter().any(|d| path_strictly_within(key, d)))
    };
    let tracker = &mut target.idle_markers;
    let mut changed = false;
    for ((form, id), request) in std::mem::take(&mut tracker.deferred_requests) {
        if request.server != server
            || request.parent_root != root
            || request.project.as_ref().is_some_and(|id| *id != project.id)
        {
            continue;
        }
        if request.unverified_root.as_ref().is_none_or(nested)
            && exact_key(&request.directory).as_ref().is_some_and(nested)
        {
            changed |= tracker.inherit(
                form,
                &request.session,
                &id,
                (&request.directory, request.observed),
                now,
                keep_unseen,
            );
        } else if dirs.is_none() {
            tracker.deferred_requests.insert((form, id), request);
        }
    }
    changed
}

pub(in crate::workspace::state::idle_markers) fn share_with_parent(
    source: &Entry,
    target: &mut Entry,
    server: &str,
    now: f64,
    keep_unseen: bool,
) -> bool {
    let (Some(root), Some(child)) = (
        target.project_root().and_then(exact_key),
        source.project_root().and_then(exact_key),
    ) else {
        return false;
    };
    if child == root {
        return false;
    }
    let owned = target
        .owned_directories
        .as_ref()
        .filter(|(id, _)| target.project.as_ref().is_some_and(|p| p.id == *id));
    let nested = |path: &(bool, String)| {
        path_strictly_within(path, &root)
            || owned.is_some_and(|(_, dirs)| dirs.iter().any(|d| path_strictly_within(path, d)))
    };
    let child_owned = source.current_owned_directories();
    let related = nested(&child) || child_owned.is_some_and(|dirs| dirs.iter().any(nested));
    let awaiting_inventory = owned.is_none() || target.catalogue.request.is_some();
    if !related && !awaiting_inventory {
        return false;
    }
    let tracker = &source.idle_markers;
    let mut changed = false;
    let mut share = |form: bool, sid: &str, id: &str, dir: &str, observed: u64, placed: bool| {
        let Some(key) = exact_key(dir) else { return };
        let under_child = path_within_or_equal(&key, &child)
            || child_owned.is_some_and(|dirs| dirs.iter().any(|d| path_within_or_equal(&key, d)));
        // A scoped pending read or verified session placement can precede
        // the child's independent worktree fetch.
        if !under_child && (child_owned.is_some() || !placed) {
            return;
        }
        if target.project.is_some() && related && nested(&key) {
            changed |=
                target
                    .idle_markers
                    .inherit(form, sid, id, (dir, observed), now, keep_unseen);
        } else if awaiting_inventory
            && !target.idle_markers.settled_requests.contains(form, id)
            && !target
                .idle_markers
                .superseded(form, sid, id, Some(dir), observed)
        {
            let deferred = &mut target.idle_markers.deferred_requests;
            let request = (form, id.to_owned());
            if deferred
                .get(&request)
                .map_or(deferred.len() < MAX_TRACKED_SESSIONS, |previous| {
                    previous.observed < observed
                })
            {
                deferred.insert(
                    request,
                    DeferredRequest {
                        server: server.into(),
                        project: target.project.as_ref().map(|p| p.id.clone()),
                        parent_root: root.clone(),
                        unverified_root: (!related).then(|| child.clone()),
                        session: sid.into(),
                        directory: dir.to_owned(),
                        observed,
                    },
                );
            }
        }
    };
    for (id, (dir, observed)) in &tracker.global_forms {
        share(true, "", id, dir, *observed, true);
    }
    for (sid, marker) in &tracker.sessions {
        if marker.pending_forms.is_empty() && marker.pending_permissions.is_empty() {
            continue;
        }
        let placement = source
            .binding
            .as_ref()
            .zip(source.project.as_ref())
            .and_then(|(backend, project)| {
                // A restored binding is verified independently of the first catalogue page.
                backend
                    .session_directory
                    .as_ref()
                    .filter(|_| backend.workspace == project.id && backend.session == *sid)
                    .cloned()
                    .or_else(|| backend.client.session_directory(&project.id, sid))
            });
        for (form, requests) in [
            (true, &marker.pending_forms),
            (false, &marker.pending_permissions),
        ] {
            for (id, &observed) in requests {
                let request_dir = tracker.request_dirs.get(&(form, id.clone()));
                let Some(dir) = request_dir
                    .or(marker.directory.as_ref())
                    .or(placement.as_ref())
                else {
                    continue;
                };
                let placed = request_dir.is_some() || placement.as_ref() == Some(dir);
                share(form, sid, id, dir, observed, placed);
            }
        }
    }
    changed
}

impl Tracker {
    // An unbound restore slot may retain only provisional evidence. It must not
    // acquire another server's markers, queue coverage or settlement history.
    pub(in crate::workspace::state::idle_markers) fn prune_deferred(
        &mut self,
        server: &str,
        retired: &[(bool, String)],
        reads: &[Arc<PendingRead>],
    ) {
        self.deferred_requests.retain(|(form, id), request| {
            request.server != server
                || !(retired.iter().any(|(kind, key)| kind == form && key == id)
                    || reads.iter().any(|read| {
                        read.form == *form
                            && read
                                .coverage(&request.session, id, Some(&request.directory), false)
                                .is_some_and(|stamp| stamp >= request.observed)
                    }))
        });
    }

    pub(super) fn inherit(
        &mut self,
        form: bool,
        sid: &str,
        id: &str,
        (dir, observed): (&str, u64),
        now: f64,
        keep_unseen: bool,
    ) -> bool {
        if self.removed_since(sid, observed) {
            return false;
        }
        let new_marker = !self.sessions.contains_key(sid);
        let changed =
            self.reconcile_request(form, sid, id, (Some(dir), observed), now, keep_unseen);
        if let Some(marker) = self.sessions.get_mut(sid)
            && (if form {
                &marker.pending_forms
            } else {
                &marker.pending_permissions
            })
            .contains_key(id)
        {
            marker.inherited_pending = true;
            marker.relay_only |= new_marker;
        }
        changed
    }
}
