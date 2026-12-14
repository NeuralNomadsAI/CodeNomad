use super::control::{OwnerAbsence, owner_absence};
use super::decode::{decode_workspace_form_rows, forms, parse_form_location};
use super::pending_accumulator::PendingRequestsOutcome;
use super::types::{
    Action, Form, FormLocation, FormOwner, FormsSnapshot, Permission, encode_uri_component,
    push_scanned_directory,
};
use super::{CONTROL_READ_BUDGET, GLOBAL_FORMS_BUDGET};
use crate::{
    backend::{Backend, read_json},
    history::{Result, valid_id},
};
use serde_json::json;
use std::time::Duration;

pub(super) struct GlobalFormsScan {
    pub(super) forms: Vec<Form>,
    pub(super) complete: bool,
    pub(super) scanned_directories: Vec<String>,
    pub(super) scanned_unscoped_global: bool,
    pub(super) attempted_directories: Vec<String>,
    pub(super) external_item_directories: Vec<(String, String)>,
    pub(super) external_permissions: Vec<Permission>,
    pub(super) external_permissions_known: bool,
    pub(super) external_permissions_complete: bool,
}

impl GlobalFormsScan {
    pub(super) fn incomplete() -> Self {
        Self {
            forms: Vec::new(),
            complete: false,
            scanned_directories: Vec::new(),
            scanned_unscoped_global: false,
            attempted_directories: Vec::new(),
            external_item_directories: Vec::new(),
            external_permissions: Vec::new(),
            external_permissions_known: false,
            external_permissions_complete: false,
        }
    }
}

impl Backend {
    /// Reads only the active session's Forms (fast, never blocked by the global worktree sweep).
    pub async fn session_forms_snapshot(&self) -> Option<Vec<Form>> {
        let session_raw = self
            .control_get_within(
                &format!("session/{}/form", self.session),
                CONTROL_READ_BUDGET,
            )
            .await
            .ok()?;
        forms(&session_raw, &self.session).ok()
    }

    /// Runs the workspace-wide global forms/permissions scan and merges it onto `session_forms`.
    pub async fn global_forms_snapshot(&self, session_forms: Vec<Form>) -> FormsSnapshot {
        self.merge_global_forms(session_forms, GLOBAL_FORMS_BUDGET)
            .await
    }

    /// Runs ONLY the workspace-wide global forms/permissions scan without re-reading the active
    /// session's `/form` endpoint (used when session Forms are fetched on their own lane).
    pub async fn global_forms_only_snapshot(&self) -> FormsSnapshot {
        self.merge_global_forms(Vec::new(), GLOBAL_FORMS_BUDGET)
            .await
    }

    /// Reconciles a failed form mutation against only its owning scope (the active session plus,
    /// for another session or global form, that exact owner) without blocking on a full sweep.
    pub async fn reconcile_form_owner_snapshot(&self, action: &Action) -> Option<FormsSnapshot> {
        let owner = match action {
            Action::Answer(_, _, _, owner) | Action::Cancel(_, owner) => owner,
            _ => return self.forms_snapshot().await,
        };
        self.reconcile_form_owner(owner).await
    }

    pub async fn reconcile_form_owner(&self, owner: &FormOwner) -> Option<FormsSnapshot> {
        self.form_owner_read(owner).await?.ok()
    }

    /// A departure affects only this occurrence. Only a verified list or an
    /// exact deletion contributes to `scanned_other_sessions`.
    pub async fn form_owner_read(
        &self,
        owner: &FormOwner,
    ) -> Option<std::result::Result<FormsSnapshot, crate::catalog::SessionAbsence>> {
        let mut out = self.session_forms_snapshot().await?;
        let mut seen: std::collections::HashSet<String> =
            out.iter().map(|form| form.id.clone()).collect();
        let mut scanned_global_directories = Vec::new();
        let mut scanned_unscoped_global = false;
        let mut scanned_other_sessions = Vec::new();
        let deadline = crate::runtime::Instant::now() + CONTROL_READ_BUDGET;
        match owner {
            FormOwner::Session => {}
            FormOwner::OtherSession(session_id) => {
                if valid_id(session_id) {
                    let timeout =
                        deadline.saturating_duration_since(crate::runtime::Instant::now());
                    if !timeout.is_zero()
                        && let Ok(response) = self
                            .client
                            .get(self.control_url(&format!("session/{session_id}/form")))
                            .timeout(timeout)
                            .send()
                            .await
                    {
                        let status = response.status();
                        match status.as_u16() {
                            403 | 404 => match owner_absence(response, session_id).await? {
                                OwnerAbsence::Deleted => {
                                    scanned_other_sessions.push(session_id.clone())
                                }
                                OwnerAbsence::Local(reason) => return Some(Err(reason)),
                            },
                            _ if status.is_success() => {
                                if let Ok(raw) = read_json(response).await
                                    && let Ok(other_forms) = forms(&raw, session_id)
                                {
                                    let mut truncated = false;
                                    for mut form in other_forms {
                                        if out.len() >= 128 {
                                            truncated = true;
                                            break;
                                        }
                                        if session_id != &self.session {
                                            form.owner =
                                                FormOwner::OtherSession(session_id.clone());
                                        }
                                        if seen.insert(form.id.clone()) {
                                            out.push(form);
                                        }
                                    }
                                    if !truncated {
                                        scanned_other_sessions.push(session_id.clone());
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                if scanned_other_sessions.is_empty() {
                    return None;
                }
            }
            FormOwner::Global(location) => {
                let mut reconciled = false;
                if let Ok((global_forms, resolved_location, complete)) = self
                    .list_global_forms_at(location.as_ref(), true, deadline)
                    .await
                    && (!global_forms.is_empty()
                        || location.as_ref().is_none_or(|l| l.workspace_id.is_none()))
                {
                    let mut truncated = false;
                    for form in global_forms {
                        if out.len() >= 128 {
                            truncated = true;
                            break;
                        }
                        if seen.insert(form.id.clone()) {
                            out.push(form);
                        }
                    }
                    if complete && !truncated {
                        if let Some(loc) = location {
                            push_scanned_directory(&mut scanned_global_directories, &loc.directory);
                        } else {
                            scanned_unscoped_global = true;
                        }
                        if let Some(resolved) = resolved_location {
                            push_scanned_directory(
                                &mut scanned_global_directories,
                                &resolved.directory,
                            );
                        }
                        reconciled = true;
                    }
                }
                if !reconciled
                    && let Some(loc) = location
                    && loc.workspace_id.is_some()
                    && let PendingRequestsOutcome::Supported(scan) = self
                        .pending_requests_global_forms(
                            std::slice::from_ref(&loc.directory),
                            true,
                            deadline,
                        )
                        .await
                {
                    let mut truncated = false;
                    for form in scan.forms {
                        if out.len() >= 128 {
                            truncated = true;
                            break;
                        }
                        if seen.insert(form.id.clone()) {
                            out.push(form);
                        }
                    }
                    if !truncated {
                        for dir in scan.scanned_directories {
                            if crate::same_server_path(&dir, &loc.directory) {
                                reconciled = true;
                            }
                            push_scanned_directory(&mut scanned_global_directories, &dir);
                        }
                        if scan.complete {
                            reconciled = true;
                        }
                    }
                }
                if !reconciled {
                    return None;
                }
            }
        }
        Some(Ok(FormsSnapshot {
            forms: out,
            global_complete: false,
            scanned_global_directories,
            scanned_unscoped_global,
            scanned_other_sessions,
            attempted_global_directories: Vec::new(),
            external_item_directories: Vec::new(),
            external_permissions: Vec::new(),
            external_permissions_known: false,
            external_permissions_complete: false,
        }))
    }

    pub async fn forms_snapshot(&self) -> Option<FormsSnapshot> {
        self.forms_snapshot_with_budgets(CONTROL_READ_BUDGET, GLOBAL_FORMS_BUDGET)
            .await
    }

    pub(super) async fn forms_snapshot_with_budgets(
        &self,
        session_budget: Duration,
        global_budget: Duration,
    ) -> Option<FormsSnapshot> {
        let session_raw = self
            .control_get_within(&format!("session/{}/form", self.session), session_budget)
            .await
            .ok()?;
        let out = forms(&session_raw, &self.session).ok()?;
        Some(self.merge_global_forms(out, global_budget).await)
    }

    async fn merge_global_forms(
        &self,
        mut out: Vec<Form>,
        global_budget: Duration,
    ) -> FormsSnapshot {
        let mut seen: std::collections::HashSet<String> =
            out.iter().map(|form| form.id.clone()).collect();
        let global_deadline = crate::runtime::Instant::now() + global_budget;
        let global = self.global_forms_within(global_deadline).await;
        let mut truncated = false;
        for form in global.forms {
            if out.len() >= 128 {
                truncated = true;
                break;
            }
            if seen.insert(form.id.clone()) {
                out.push(form);
            }
        }
        FormsSnapshot {
            forms: out,
            global_complete: global.complete && !truncated,
            scanned_global_directories: if truncated {
                Vec::new()
            } else {
                global.scanned_directories
            },
            scanned_unscoped_global: !truncated && global.scanned_unscoped_global,
            scanned_other_sessions: Vec::new(),
            attempted_global_directories: global.attempted_directories,
            external_item_directories: global.external_item_directories,
            external_permissions: global.external_permissions,
            external_permissions_known: global.external_permissions_known,
            external_permissions_complete: global.external_permissions_complete,
        }
    }

    async fn workspace_form_directories(
        &self,
        deadline: crate::runtime::Instant,
    ) -> Option<(Vec<String>, bool)> {
        const MAX_WORKTREE_INVENTORY: usize = 4096;
        const WORKTREE_INVENTORY_BYTES: usize = 8 * 1024 * 1024;
        let timeout = deadline.saturating_duration_since(crate::runtime::Instant::now());
        if timeout.is_zero() {
            return None;
        }
        let response = self
            .client
            .get(format!(
                "{}api/workspaces/{}/worktrees",
                self.base, self.workspace
            ))
            .timeout(timeout)
            .send()
            .await
            .and_then(|r| r.error_for_status())
            .ok()?;
        let data = crate::backend::read_json_limited(response, WORKTREE_INVENTORY_BYTES)
            .await
            .ok()?;
        let trees = data["worktrees"].as_array()?;
        if trees.len() > MAX_WORKTREE_INVENTORY {
            return None;
        }
        let mut dirs = Vec::new();
        let mut all_fit = true;
        for tree in trees {
            if tree["nestedFolderMissing"].as_bool() == Some(true) {
                continue;
            }
            let Some(dir) = tree["serviceDirectory"]
                .as_str()
                .or_else(|| tree["directory"].as_str())
                .filter(|d| !d.trim().is_empty() && !d.contains('\0') && d.len() <= 4096)
            else {
                all_fit = false;
                continue;
            };
            if !dirs.iter().any(|existing: &String| existing == dir) {
                if dirs.len() >= MAX_WORKTREE_INVENTORY {
                    all_fit = false;
                    break;
                }
                dirs.push(dir.to_owned());
            }
        }
        Some((dirs, all_fit))
    }

    pub(super) async fn list_global_forms_at(
        &self,
        location: Option<&FormLocation>,
        include_other_sessions: bool,
        deadline: crate::runtime::Instant,
    ) -> Result<(Vec<Form>, Option<FormLocation>, bool)> {
        let timeout = deadline.saturating_duration_since(crate::runtime::Instant::now());
        if timeout.is_zero() {
            return Err("control read timed out".into());
        }
        let mut req = self.client.get(self.control_url("form")).timeout(timeout);
        let fallback_dir = location.map(|loc| loc.directory.as_str());
        if let Some(loc) = location {
            req = req.query(&[("location[directory]", loc.directory.as_str())]);
            if let Some(workspace_id) = &loc.workspace_id {
                let context = json!({
                    "directory": loc.directory,
                    "workspaceID": workspace_id,
                })
                .to_string();
                req = req.header("x-codenomad-location", encode_uri_component(&context));
            }
        }
        let response = req.send().await?.error_for_status()?;
        let body = read_json(response).await?;
        let rows = body["data"].as_array().ok_or("invalid workspace forms")?;
        let resolved_location = parse_form_location(&body["location"], fallback_dir);
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let decoded = decode_workspace_form_rows(
            rows,
            &self.session,
            include_other_sessions,
            &resolved_location,
            &mut seen,
            &mut out,
        );
        let complete = decoded && body["complete"].as_bool() != Some(false);
        Ok((out, resolved_location, complete))
    }

    async fn global_forms_within(&self, deadline: crate::runtime::Instant) -> GlobalFormsScan {
        let Some((directories, all_dirs_fit)) = self.workspace_form_directories(deadline).await
        else {
            // Worktree discovery failed: attempt a best-effort unscoped read so new default-scope
            // forms appear, while keeping the scan incomplete to retain other worktrees' forms.
            if let Ok((forms, resolved_location, complete)) =
                self.list_global_forms_at(None, true, deadline).await
            {
                let mut scanned_directories = Vec::new();
                let mut external_item_directories = Vec::new();
                if let Some(loc) = resolved_location {
                    if complete {
                        push_scanned_directory(&mut scanned_directories, &loc.directory);
                    }
                    for form in &forms {
                        if matches!(form.owner, FormOwner::OtherSession(_)) {
                            external_item_directories
                                .push((form.id.clone(), loc.directory.clone()));
                        }
                    }
                }
                return GlobalFormsScan {
                    forms,
                    complete: false,
                    scanned_directories,
                    scanned_unscoped_global: complete,
                    attempted_directories: Vec::new(),
                    external_item_directories,
                    external_permissions: Vec::new(),
                    external_permissions_known: false,
                    external_permissions_complete: false,
                };
            }
            return GlobalFormsScan::incomplete();
        };
        if directories.is_empty() {
            if let Ok((forms, resolved_location, complete)) =
                self.list_global_forms_at(None, true, deadline).await
            {
                let mut scanned_directories = Vec::new();
                let mut external_item_directories = Vec::new();
                if let Some(loc) = resolved_location {
                    if complete {
                        push_scanned_directory(&mut scanned_directories, &loc.directory);
                    }
                    for form in &forms {
                        if matches!(form.owner, FormOwner::OtherSession(_)) {
                            external_item_directories
                                .push((form.id.clone(), loc.directory.clone()));
                        }
                    }
                }
                return GlobalFormsScan {
                    forms,
                    complete: all_dirs_fit && complete,
                    scanned_directories,
                    scanned_unscoped_global: complete,
                    attempted_directories: Vec::new(),
                    external_item_directories,
                    external_permissions: Vec::new(),
                    external_permissions_known: false,
                    external_permissions_complete: false,
                };
            }
            return GlobalFormsScan::incomplete();
        }
        match self
            .pending_requests_global_forms(&directories, all_dirs_fit, deadline)
            .await
        {
            PendingRequestsOutcome::Supported(scan) => return scan,
            PendingRequestsOutcome::Failed => return GlobalFormsScan::incomplete(),
            PendingRequestsOutcome::Unsupported => {}
        }
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut scanned_directories = Vec::new();
        let mut attempted_directories = Vec::new();
        let mut external_item_directories = Vec::new();
        let start_offset = self.client.pending_scan_cursor(&self.workspace) % directories.len();
        let mut all_ok = all_dirs_fit && directories.len() <= 16;
        let mut tried = 0usize;
        for dir in directories[start_offset..]
            .iter()
            .chain(&directories[..start_offset])
            .take(16)
        {
            // Never mark or advance past directories that could not be queried because the budget
            // already expired.
            if deadline
                .saturating_duration_since(crate::runtime::Instant::now())
                .is_zero()
            {
                all_ok = false;
                break;
            }
            attempted_directories.push(dir.clone());
            let loc = FormLocation {
                directory: dir.clone(),
                workspace_id: None,
            };
            match self.list_global_forms_at(Some(&loc), true, deadline).await {
                Ok((forms, resolved_location, complete)) => {
                    let mut truncated = false;
                    for form in forms {
                        if out.len() >= 128 {
                            truncated = true;
                            break;
                        }
                        if seen.insert(form.id.clone()) {
                            if matches!(form.owner, FormOwner::OtherSession(_)) {
                                external_item_directories.push((form.id.clone(), dir.clone()));
                            }
                            out.push(form);
                        }
                    }
                    if complete && !truncated {
                        push_scanned_directory(&mut scanned_directories, dir);
                        if let Some(resolved) = resolved_location {
                            push_scanned_directory(&mut scanned_directories, &resolved.directory);
                        }
                    } else {
                        all_ok = false;
                    }
                    if truncated {
                        // Resume at the first directory whose results did not fit.
                        break;
                    }
                }
                Err(_) => {
                    all_ok = false;
                }
            }
            tried += 1;
        }
        if all_ok {
            self.client.set_pending_scan_cursor(&self.workspace, 0);
        } else if tried > 0 && directories.len() > 1 {
            self.client.set_pending_scan_cursor(
                &self.workspace,
                (start_offset + tried) % directories.len(),
            );
        }
        GlobalFormsScan {
            forms: out,
            complete: all_ok,
            scanned_directories,
            scanned_unscoped_global: false,
            attempted_directories,
            external_item_directories,
            external_permissions: Vec::new(),
            external_permissions_known: false,
            external_permissions_complete: false,
        }
    }
}
