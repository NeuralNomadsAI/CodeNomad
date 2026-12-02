use super::decode::{decode_workspace_form_rows, parse_form_location};
use super::forms::GlobalFormsScan;
use super::types::{Form, FormOwner, Permission, push_scanned_directory};
use serde_json::Value;

pub(super) enum PendingRequestsOutcome {
    Supported(GlobalFormsScan),
    Unsupported,
    Failed,
}

pub(super) enum PendingRequestsBatchOutcome {
    Entries(Vec<Value>),
    Unsupported,
    Failed { timed_out: bool },
}

pub(super) struct PendingScanAccumulator<'a> {
    session: &'a str,
    pub(super) out: Vec<Form>,
    seen: std::collections::HashSet<String>,
    pub(super) ext_perms: Vec<Permission>,
    seen_perms: std::collections::HashSet<String>,
    pub(super) perms_truncated: bool,
    pub(super) scanned_directories: Vec<String>,
    pub(super) attempted_directories: Vec<String>,
    pub(super) external_item_directories: Vec<(String, String)>,
    pub(super) any_batch_ok: bool,
    pub(super) all_ok: bool,
    pub(super) first_incomplete_pos: Option<usize>,
}

impl<'a> PendingScanAccumulator<'a> {
    pub(super) fn new(session: &'a str, all_dirs_fit: bool) -> Self {
        Self {
            session,
            out: Vec::new(),
            seen: std::collections::HashSet::new(),
            ext_perms: Vec::new(),
            seen_perms: std::collections::HashSet::new(),
            perms_truncated: false,
            scanned_directories: Vec::new(),
            attempted_directories: Vec::new(),
            external_item_directories: Vec::new(),
            any_batch_ok: false,
            all_ok: all_dirs_fit,
            first_incomplete_pos: None,
        }
    }

    pub(super) fn record_attempted(&mut self, batch: &[String]) {
        const MAX_ATTEMPTED: usize = 4096;
        for dir in batch {
            if self.attempted_directories.len() >= MAX_ATTEMPTED {
                break;
            }
            self.attempted_directories.push(dir.clone());
        }
    }

    pub(super) fn ingest_batch(
        &mut self,
        batch_start: usize,
        outcome: PendingRequestsBatchOutcome,
    ) {
        let entries = match outcome {
            PendingRequestsBatchOutcome::Entries(entries) => {
                self.any_batch_ok = true;
                entries
            }
            PendingRequestsBatchOutcome::Failed { .. }
            | PendingRequestsBatchOutcome::Unsupported => {
                self.all_ok = false;
                self.first_incomplete_pos.get_or_insert(batch_start);
                return;
            }
        };
        if self.out.len() >= 128 {
            self.all_ok = false;
            self.first_incomplete_pos.get_or_insert(batch_start);
            return;
        }
        let mut batch_ok = entries.len() <= 64;
        if !batch_ok {
            self.all_ok = false;
        }
        for entry in entries.iter().take(64) {
            if entry["status"] != "ok" {
                self.all_ok = false;
                batch_ok = false;
                continue;
            }
            let Some(entry_dir) = entry["directory"].as_str().filter(|d| !d.trim().is_empty())
            else {
                self.all_ok = false;
                batch_ok = false;
                continue;
            };
            let Some(locations) = entry["locations"].as_array() else {
                self.all_ok = false;
                batch_ok = false;
                continue;
            };
            let mut entry_complete = locations.len() <= 64;
            let mut loc_dirs = Vec::new();
            for loc_entry in locations.iter().take(64) {
                let location = parse_form_location(&loc_entry["location"], Some(entry_dir));
                let item_dir = location
                    .as_ref()
                    .map_or(entry_dir, |loc| loc.directory.as_str());
                if let Some(ref loc) = location {
                    loc_dirs.push(loc.directory.clone());
                }
                if let Some(perm_val) = loc_entry.get("permissions") {
                    if perm_val.as_array().is_some_and(|rows| rows.len() > 128) {
                        self.perms_truncated = true;
                        entry_complete = false;
                    }
                    if let Ok(parsed) = crate::agent_permissions::parse_array_any(perm_val) {
                        for perm in parsed {
                            if perm.session_id == self.session {
                                continue;
                            }
                            if self.ext_perms.len() >= 128 {
                                self.perms_truncated = true;
                                entry_complete = false;
                                break;
                            }
                            if self.seen_perms.insert(perm.id.clone()) {
                                self.external_item_directories
                                    .push((perm.id.clone(), item_dir.to_owned()));
                                self.ext_perms.push(perm);
                            }
                        }
                    } else {
                        self.perms_truncated = true;
                        entry_complete = false;
                    }
                } else {
                    self.perms_truncated = true;
                    entry_complete = false;
                }
                if let Some(form_rows) = loc_entry["forms"].as_array() {
                    if form_rows.len() > 128 {
                        entry_complete = false;
                    } else {
                        let before = self.out.len();
                        decode_workspace_form_rows(
                            form_rows,
                            self.session,
                            true,
                            &location,
                            &mut self.seen,
                            &mut self.out,
                        );
                        for form in &self.out[before..] {
                            if matches!(form.owner, FormOwner::OtherSession(_)) {
                                self.external_item_directories
                                    .push((form.id.clone(), item_dir.to_owned()));
                            }
                        }
                        if self.out.len() >= 128 && self.out.len() > before {
                            entry_complete = false;
                            self.all_ok = false;
                            batch_ok = false;
                            break;
                        }
                    }
                } else {
                    entry_complete = false;
                }
            }
            if entry_complete {
                push_scanned_directory(&mut self.scanned_directories, entry_dir);
                for dir in loc_dirs {
                    push_scanned_directory(&mut self.scanned_directories, &dir);
                }
            } else {
                self.all_ok = false;
                batch_ok = false;
            }
            if self.out.len() >= 128 {
                self.all_ok = false;
                batch_ok = false;
                break;
            }
        }
        if !batch_ok {
            self.first_incomplete_pos.get_or_insert(batch_start);
        }
    }
}

pub(super) fn split_pending_request_batches_capped(
    directories: &[String],
    max_dirs: Option<usize>,
) -> Vec<Vec<String>> {
    const MAX_BATCH_DIRS: usize = 16;
    const MAX_QUERY_BYTES: usize = 6000;
    let limit = max_dirs.unwrap_or(MAX_BATCH_DIRS).clamp(1, MAX_BATCH_DIRS);
    let mut batches = Vec::new();
    let mut current = Vec::new();
    let mut query_bytes = 0usize;
    for dir in directories {
        // Worst-case percent-encoded contribution: `directories=` (12) + 3 * len + `&` (1).
        let encoded = 13 + dir.len().saturating_mul(3);
        if !current.is_empty()
            && (current.len() >= limit || query_bytes.saturating_add(encoded) > MAX_QUERY_BYTES)
        {
            batches.push(std::mem::take(&mut current));
            query_bytes = 0;
        }
        current.push(dir.clone());
        query_bytes = query_bytes.saturating_add(encoded);
    }
    if !current.is_empty() {
        batches.push(current);
    }
    batches
}
