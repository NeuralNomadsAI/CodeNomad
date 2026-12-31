mod budget;
mod fit;
mod mixed_tier;
#[cfg(test)]
mod tests;

pub(super) use budget::prepare_draft_budget;

use super::{
    Error, MAX_DRAFT, MAX_DRAFTS, NO_SESSION_DRAFT_ID, Snapshot, Tab, Workspace, draft_id, encode,
    is_recovered_draft_id, validate,
};
use crate::composer::draft_storage::SavedParts;
use std::cmp::Reverse;

pub(super) fn encode_for_save(snapshot: &Snapshot) -> Result<(Vec<u8>, bool), Error> {
    if let Ok(bytes) = encode(snapshot) {
        return Ok((bytes, false));
    }
    let mut valid = snapshot.clone();
    let dropped_drafts = prepare_draft_budget(&mut valid);
    if let Ok(bytes) = encode(&valid) {
        return Ok((bytes, dropped_drafts));
    }
    discard_unfittable_pastes(&mut valid);
    for tab in &mut valid.tabs {
        let Tab::Workspace(saved) = tab else { continue };
        saved.project_name = saved
            .project_name
            .as_deref()
            .and_then(super::normalize_project_name);
        let mut shell = saved.clone();
        shell.view.archived_for_prompt_receipts = false;
        shell.drafts.clear();
        shell.attachment_drafts.clear();
        shell.attachment_parts.clear();
        if validate(&Snapshot {
            revision: snapshot.revision,
            saved_at: snapshot.saved_at,
            panel_widths: snapshot.panel_widths,
            file_wrap: snapshot.file_wrap,
            tabs: vec![Tab::Workspace(shell)],
            active: Some(0),
        })
        .is_err()
        {
            *tab = Tab::Blank;
            continue;
        }
        saved.drafts.retain(|id, text| {
            draft_id(id) && codenomad_client::within_utf16_units(text, MAX_DRAFT)
        });
        while saved.drafts.len() > MAX_DRAFTS {
            let Some(id) = saved
                .drafts
                .iter()
                .max_by_key(|(id, text)| {
                    (
                        Reverse(cap_priority(saved, id)),
                        text.encode_utf16().count(),
                        id.as_str(),
                    )
                })
                .map(|(id, _)| id.clone())
            else {
                break;
            };
            saved.drafts.remove(&id);
            saved.attachment_drafts.remove(&id);
            saved.attachment_parts.remove(&id);
        }
        saved
            .attachment_drafts
            .extend(saved.attachment_parts.keys().cloned());
        saved.attachment_drafts.retain(|id| draft_id(id));
        saved
            .attachment_parts
            .retain(|id, parts| saved.attachment_drafts.contains(id) && parts.valid());
        while saved.attachment_drafts.len() > MAX_DRAFTS {
            let Some(id) = saved
                .attachment_drafts
                .iter()
                .max_by_key(|id| {
                    let part_len = saved
                        .attachment_parts
                        .get(id.as_str())
                        .and_then(|parts| part_bytes(parts).ok())
                        .unwrap_or(0);
                    (
                        Reverse(cap_priority(saved, id)),
                        !saved.drafts.contains_key(id.as_str()),
                        part_len,
                        id.as_str(),
                    )
                })
                .cloned()
            else {
                break;
            };
            saved.attachment_drafts.remove(&id);
            saved.attachment_parts.remove(&id);
            // Never leave a retained text draft stripped of its attachment marker/parts.
            saved.drafts.remove(&id);
        }
    }
    fit::fit_text(&mut valid)?;
    fit::fit_parts(&mut valid).map(|bytes| (bytes, true))
}

fn discard_unfittable_pastes(snapshot: &mut Snapshot) {
    for tab in &mut snapshot.tabs {
        if let Tab::Workspace(saved) = tab {
            for parts in saved.attachment_parts.values_mut() {
                if parts.pastes_exhaust_snapshot() {
                    parts.discard_pasted_text();
                }
            }
        }
    }
}

fn cap_priority(saved: &Workspace, id: &str) -> u8 {
    if saved.active_session_id.as_deref() == Some(id) {
        3
    } else if id == NO_SESSION_DRAFT_ID {
        2
    } else if is_recovered_draft_id(id) {
        1
    } else {
        0
    }
}

fn priority(active: bool, saved: &Workspace, id: &str) -> u8 {
    let rank = cap_priority(saved, id);
    if rank == 0 {
        0
    } else if active {
        rank + 3
    } else {
        rank
    }
}

fn part_bytes(parts: &SavedParts) -> Result<usize, Error> {
    serde_json::to_vec(&parts.encode())
        .map(|bytes| bytes.len())
        .map_err(|_| Error::Malformed)
}
