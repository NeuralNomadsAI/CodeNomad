use super::super::{MAX_DRAFTS, MAX_SAVED_ARCHIVES, Snapshot, Tab, Workspace};

/// Admission and saving both give drafts and receipts priority over branch expansion.
/// Returns whether any archived draft had to be omitted.
pub(in crate::workspace) fn prepare_draft_budget(snapshot: &mut Snapshot) -> bool {
    for tab in &mut snapshot.tabs {
        if let Tab::Workspace(saved) = tab {
            saved.view.expanded_session_ids.clear();
        }
    }
    trim_receipts(snapshot);
    snapshot.tabs.retain(|tab| {
        !matches!(tab, Tab::Workspace(w)
            if w.view.archived_for_prompt_receipts && !w.persist_closed_drafts())
    });
    let mut excess = snapshot
        .tabs
        .iter()
        .filter(|tab| matches!(tab, Tab::Workspace(w) if w.view.archived_for_prompt_receipts))
        .count()
        .saturating_sub(MAX_SAVED_ARCHIVES);
    let mut dropped_drafts = false;
    for keep_drafts in [true, false] {
        if excess == 0 {
            break;
        }
        // Archived tabs are appended in closure order. Open tab indices stay unchanged.
        snapshot.tabs.retain(|tab| {
            if excess > 0
                && let Tab::Workspace(w) = tab
                && w.view.archived_for_prompt_receipts
                && (!keep_drafts || !w.has_saved_draft())
            {
                excess -= 1;
                dropped_drafts |= w.has_saved_draft();
                return false;
            }
            true
        });
    }
    dropped_drafts
}

fn trim_receipts(snapshot: &mut Snapshot) {
    let open = |owner: &Workspace, session: &str, current_only: bool| {
        snapshot.tabs.iter().enumerate().any(|(index, tab)| {
            (!current_only || snapshot.active == Some(index))
                && matches!(tab, Tab::Workspace(w)
                    if !w.view.archived_for_prompt_receipts
                        && w.active_session_id.as_deref() == Some(session)
                        && super::super::state::same_backend(w, owner))
        })
    };
    let mut receipts = Vec::new();
    for (index, tab) in snapshot.tabs.iter().enumerate() {
        let Tab::Workspace(w) = tab else { continue };
        let priority = |session| {
            if open(w, session, true) {
                2
            } else {
                u8::from(open(w, session, false))
            }
        };
        receipts.extend(
            w.view
                .pending_prompts
                .iter()
                .map(|(session, prompt)| (priority(session), &prompt.id, index, session, false)),
        );
        receipts.extend(
            w.view
                .pending_commands
                .iter()
                .map(|(id, command)| (priority(&command.session), id, index, id, true)),
        );
    }
    let excess = receipts.len().saturating_sub(MAX_DRAFTS);
    if excess == 0 {
        return;
    }
    // Both kinds use ascending OpenCode message IDs. Trim the oldest archives first.
    receipts.sort_unstable();
    let expired: Vec<_> = receipts
        .into_iter()
        .take(excess)
        .map(|(_, _, index, key, command)| (index, key.clone(), command))
        .collect();
    for (index, key, command) in expired {
        if let Tab::Workspace(w) = &mut snapshot.tabs[index] {
            if command {
                w.view.pending_commands.remove(&key);
            } else {
                w.view.pending_prompts.remove(&key);
            }
        }
    }
}
