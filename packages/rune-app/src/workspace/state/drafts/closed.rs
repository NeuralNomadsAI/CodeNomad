use super::{ClearAuthority, DraftCopy, LiveDraft};
use crate::composer::draft_storage::SavedParts;
use crate::workspace::is_recovered_draft_id;
use crate::workspace::state::{Tab, Ui, same_project};

fn live_has_authored_content(draft: &LiveDraft) -> bool {
    draft.text.as_deref().is_some_and(|text| !text.is_empty())
        || draft
            .parts
            .as_ref()
            .is_some_and(|(parts, missing)| !parts.attachments.is_empty() || *missing)
}

pub(super) fn has_draft_content(
    item: &crate::workspace::state::Entry,
    saved: &crate::workspace::Workspace,
    key: &str,
) -> bool {
    saved.drafts.get(key).is_some_and(|text| !text.is_empty())
        || saved.attachment_drafts.contains(key)
        || saved.attachment_parts.contains_key(key)
        || item
            .live_drafts
            .get(key)
            .is_some_and(live_has_authored_content)
}

fn workspace_has_draft_key(saved: &crate::workspace::Workspace, key: &str) -> bool {
    saved.drafts.contains_key(key)
        || saved.attachment_drafts.contains(key)
        || saved.attachment_parts.contains_key(key)
}

pub(super) fn workspace_has_draft_content(saved: &crate::workspace::Workspace, key: &str) -> bool {
    saved.drafts.get(key).is_some_and(|text| !text.is_empty())
        || saved.attachment_drafts.contains(key)
        || saved.attachment_parts.contains_key(key)
}

pub(super) fn project_has_any_draft_key(
    ui: &Ui,
    scope: &crate::workspace::Workspace,
    key: &str,
) -> bool {
    ui.entries.iter().any(|entry| {
        matches!(&entry.saved, Tab::Workspace(w) if same_project(scope, w)
            && (workspace_has_draft_key(w, key) || entry.live_drafts.contains_key(key)))
    }) || ui
        .closed
        .iter()
        .any(|w| same_project(scope, w) && workspace_has_draft_key(w, key))
}

pub(super) fn project_has_draft_content(
    ui: &Ui,
    scope: &crate::workspace::Workspace,
    key: &str,
) -> bool {
    ui.entries.iter().any(|entry| {
        matches!(&entry.saved, Tab::Workspace(w) if same_project(scope, w)
            && has_draft_content(entry, w, key))
    }) || ui
        .closed
        .iter()
        .any(|w| same_project(scope, w) && workspace_has_draft_content(w, key))
}

pub(super) fn other_project_has_draft_content(
    ui: &Ui,
    exclude_index: usize,
    scope: &crate::workspace::Workspace,
    key: &str,
) -> bool {
    ui.entries.iter().enumerate().any(|(idx, entry)| {
        idx != exclude_index
            && matches!(&entry.saved, Tab::Workspace(w) if same_project(scope, w)
                && has_draft_content(entry, w, key))
    }) || ui
        .closed
        .iter()
        .any(|w| same_project(scope, w) && workspace_has_draft_content(w, key))
}

pub(super) fn earliest_recovered_draft_id(
    item: &crate::workspace::state::Entry,
    saved: &crate::workspace::Workspace,
) -> Option<String> {
    saved
        .drafts
        .keys()
        .chain(saved.attachment_drafts.iter())
        .chain(saved.attachment_parts.keys())
        .chain(item.live_drafts.keys())
        .filter(|id| is_recovered_draft_id(id) && has_draft_content(item, saved, id))
        .min()
        .cloned()
}

pub(super) struct MovedDraft {
    text: Option<String>,
    had_attachment_flag: bool,
    parts: Option<SavedParts>,
    live: Option<LiveDraft>,
}

pub(super) fn take_draft_for_move(
    item: &mut crate::workspace::state::Entry,
    saved: &mut crate::workspace::Workspace,
    from: &str,
) -> MovedDraft {
    let text = saved.drafts.remove(from);
    let had_attachment_flag = saved.attachment_drafts.remove(from);
    let parts = saved.attachment_parts.remove(from);
    let live = item.live_drafts.remove(from);
    item.cleared.remove(from);
    item.pending_drafts.remove(from);
    MovedDraft {
        text,
        had_attachment_flag,
        parts,
        live,
    }
}

pub(super) fn insert_moved_draft(
    item: &mut crate::workspace::state::Entry,
    saved: &mut crate::workspace::Workspace,
    to: &str,
    moved: MovedDraft,
) {
    if let Some(text) = moved.text
        && !text.is_empty()
    {
        saved.drafts.insert(to.into(), text);
    }
    if moved.had_attachment_flag || moved.parts.is_some() {
        saved.attachment_drafts.insert(to.into());
    }
    if let Some(parts) = moved.parts {
        saved.attachment_parts.insert(to.into(), parts);
    }
    if let Some(live) = moved.live
        && live_has_authored_content(&live)
    {
        // Never carry a dead session's unconfirmed send lock onto a recovered or new draft.
        item.live_drafts.insert(
            to.into(),
            LiveDraft {
                text: live.text.filter(|t| !t.is_empty()),
                parts: live.parts,
                unconfirmed: None,
                restored_command: None,
            },
        );
    }
    item.cleared.remove(to);
}

pub(super) fn move_draft_between_keys(
    item: &mut crate::workspace::state::Entry,
    saved: &mut crate::workspace::Workspace,
    from: &str,
    to: &str,
) {
    let moved = take_draft_for_move(item, saved, from);
    insert_moved_draft(item, saved, to, moved);
}

pub(in crate::workspace::state) struct ClosedBundle {
    pub(in crate::workspace::state) closed_idx: usize,
    pub(in crate::workspace::state) text: Option<String>,
    pub(in crate::workspace::state) attachment_draft: bool,
    pub(in crate::workspace::state) attachment_parts: Option<SavedParts>,
    pub(in crate::workspace::state) from_restored: bool,
    pub(in crate::workspace::state) derived_from: Option<DraftCopy>,
}

impl ClosedBundle {
    fn has_content(&self) -> bool {
        self.text.as_deref().is_some_and(|t| !t.is_empty())
            || self.attachment_draft
            || self.attachment_parts.is_some()
    }

    fn as_copy(&self) -> Option<DraftCopy> {
        DraftCopy::from_parts(
            self.text.clone(),
            self.attachment_draft,
            self.attachment_parts.clone(),
        )
    }
}

pub(in crate::workspace::state) struct ClosedState {
    pub(in crate::workspace::state) bundle: Option<ClosedBundle>,
    pub(in crate::workspace::state) explicitly_cleared: bool,
}

pub(in crate::workspace::state) fn collect_open_clear_authorities(
    ui: &Ui,
    scope: &crate::workspace::state::ProjectScope,
    session_id: &str,
) -> Vec<ClearAuthority> {
    collect_open_clear_authorities_for(&ui.entries, scope, session_id)
}

pub(in crate::workspace::state) fn collect_open_clear_authorities_for<'a>(
    entries: impl IntoIterator<Item = &'a crate::workspace::state::Entry>,
    scope: &crate::workspace::state::ProjectScope,
    session_id: &str,
) -> Vec<ClearAuthority> {
    entries
        .into_iter()
        .filter_map(|entry| {
            let Tab::Workspace(saved) = &entry.saved else {
                return None;
            };
            if !scope.matches(saved)
                || !entry.cleared.contains(session_id)
                || has_draft_content(entry, saved, session_id)
            {
                return None;
            }
            entry.clear_authority.get(session_id).cloned()
        })
        .collect()
}

pub(in crate::workspace::state) fn peek_closed_state_for_scope(
    ui: &Ui,
    scope: &crate::workspace::state::ProjectScope,
    session_id: &str,
    open_clear_authorities: &[ClearAuthority],
) -> ClosedState {
    let (bundles, explicitly_cleared) =
        collect_closed_bundles_for_recovery(ui, scope, session_id, open_clear_authorities);
    let bundle = bundles.into_iter().next();
    ClosedState {
        explicitly_cleared: explicitly_cleared && bundle.is_none(),
        bundle,
    }
}

pub(in crate::workspace::state) fn collect_closed_bundles_for_recovery(
    ui: &Ui,
    scope: &crate::workspace::state::ProjectScope,
    session_id: &str,
    open_clear_authorities: &[ClearAuthority],
) -> (Vec<ClosedBundle>, bool) {
    let mut raw: Vec<ClosedBundle> = Vec::new();
    let mut explicitly_cleared = false;
    for (idx, w) in ui.closed.iter().enumerate() {
        if !scope.matches(w) {
            continue;
        }
        let entry_text = w.drafts.get(session_id);
        let has_att =
            w.attachment_drafts.contains(session_id) || w.attachment_parts.contains_key(session_id);
        if entry_text.is_none() && !has_att {
            continue;
        }
        if entry_text.is_some_and(String::is_empty) && !has_att {
            raw.clear();
            explicitly_cleared = true;
            continue;
        }
        let is_restored = ui
            .closed_restored
            .get(idx)
            .is_none_or(|set| set.contains(session_id));
        if is_restored {
            let copy = DraftCopy::from_workspace(w, session_id);
            if copy.is_some()
                && open_clear_authorities
                    .iter()
                    .any(|auth| auth.matches_restored(copy.as_ref()))
            {
                continue;
            }
        }
        let derived_from = ui
            .closed_derived_from
            .get(idx)
            .and_then(|map| map.get(session_id))
            .cloned()
            .or_else(|| {
                is_restored
                    .then(|| DraftCopy::from_workspace(w, session_id))
                    .flatten()
            });
        let bundle = ClosedBundle {
            closed_idx: idx,
            text: entry_text.filter(|t| !t.is_empty()).cloned(),
            attachment_draft: has_att,
            attachment_parts: w.attachment_parts.get(session_id).cloned(),
            from_restored: is_restored,
            derived_from,
        };
        if bundle.has_content() {
            explicitly_cleared = false;
            raw.push(bundle);
        }
    }
    let mut superseded_origins: Vec<DraftCopy> = Vec::new();
    for bundle in &raw {
        if !bundle.from_restored {
            if let Some(origin) = bundle.derived_from.as_ref() {
                superseded_origins.push(origin.clone());
            }
            if let Some(copy) = bundle.as_copy() {
                superseded_origins.push(copy);
            }
        }
    }
    let mut independent = Vec::new();
    let mut restored = Vec::new();
    let mut seen_restored: Vec<DraftCopy> = Vec::new();
    // Walk newest-first so both independent and restored candidates share one canonical
    // priority order across projection, delivery, and deletion recovery.
    for bundle in raw.into_iter().rev() {
        if bundle.from_restored {
            let Some(copy) = bundle.as_copy() else {
                continue;
            };
            if superseded_origins.contains(&copy) || seen_restored.contains(&copy) {
                continue;
            }
            seen_restored.push(copy);
            restored.push(bundle);
        } else {
            independent.push(bundle);
        }
    }
    independent.extend(restored);
    let cleared = explicitly_cleared && independent.is_empty();
    (independent, cleared)
}

pub(super) fn purge_closed_session(
    ui: &mut Ui,
    scope: &crate::workspace::Workspace,
    session_id: &str,
) -> bool {
    let mut cleaned = false;
    for (idx, w) in ui.closed.iter_mut().enumerate() {
        if !same_project(scope, w) {
            continue;
        }
        cleaned |= w.drafts.remove(session_id).is_some();
        cleaned |= w.attachment_drafts.remove(session_id);
        cleaned |= w.attachment_parts.remove(session_id).is_some();
        if let Some(restored) = ui.closed_restored.get_mut(idx) {
            restored.remove(session_id);
        }
        if let Some(derived) = ui.closed_derived_from.get_mut(idx) {
            derived.remove(session_id);
        }
        if let Some(attempts) = ui.closed_unconfirmed_attempts.get_mut(idx) {
            attempts.remove(session_id);
        }
    }
    cleaned
}
