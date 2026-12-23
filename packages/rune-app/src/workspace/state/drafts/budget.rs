use super::MAX_WINDOW_DEVICE_FILES;
use crate::composer::draft_storage::{MAX_DEVICE_BYTES, SavedParts};
use crate::workspace::NO_SESSION_DRAFT_ID;
use crate::workspace::state::{State, Tab, Ui, same_project};

pub(super) fn oversized(text: &str) -> bool {
    text.encode_utf16()
        .nth(crate::workspace::MAX_DRAFT)
        .is_some()
}

pub fn window_inline_usage_without_history(
    s: &State,
    seen: &mut std::collections::HashSet<usize>,
    include_active_draft: bool,
) -> (usize, usize) {
    let (mut files, mut bytes) = s
        .composer
        .add_unique_inline_usage(seen, include_active_draft);
    let Some(ui) = &s.workspace else {
        return (files, bytes);
    };
    let active_session = crate::workspace::state::active_session(s);
    for (index, entry) in ui.entries.iter().enumerate() {
        if index != ui.active
            && let Some(cache) = entry.cache.as_ref()
        {
            let (f, b) = cache.add_unique_inline_usage(seen);
            files = files.saturating_add(f);
            bytes = bytes.saturating_add(b);
        }
        for (key, draft) in &entry.live_drafts {
            if index == ui.active && Some(key.as_str()) == active_session {
                continue;
            }
            if let Some((base, _)) = draft.parts.as_ref() {
                let (f, b) = base.add_unique_inline_usage(seen);
                files = files.saturating_add(f);
                bytes = bytes.saturating_add(b);
            }
        }
    }
    let mut add_saved = |parts: &SavedParts, has_live_copy: bool| {
        for payload in parts.blobs().filter_map(|blob| blob.bytes.as_ref()) {
            let newly_accounted = if payload.is_empty() {
                !has_live_copy
            } else {
                seen.insert(std::sync::Arc::as_ptr(payload) as *const u8 as usize)
            };
            if newly_accounted {
                files += 1;
                bytes += payload.len();
            }
        }
    };
    for (index, entry) in ui.entries.iter().enumerate() {
        if let Tab::Workspace(saved) = &entry.saved {
            for (key, parts) in &saved.attachment_parts {
                let has_live_copy = entry.pending_drafts.contains(key)
                    || entry
                        .live_drafts
                        .get(key)
                        .is_some_and(|draft| draft.parts.is_some())
                    || index == ui.active && key == active_session.unwrap_or(NO_SESSION_DRAFT_ID);
                add_saved(parts, has_live_copy);
            }
        }
    }
    for saved in
        ui.closed
            .iter()
            .chain(s.temporary.stashed_for_snapshot().and_then(
                |stashed| match &stashed.entry.saved {
                    Tab::Workspace(saved) => Some(saved),
                    Tab::Blank | Tab::SideCar(_) => None,
                },
            ))
    {
        for parts in saved.attachment_parts.values() {
            add_saved(parts, false);
        }
    }
    (files, bytes)
}

pub fn attachment_draft_admissible(s: &State) -> bool {
    draft_admissible(s, false)
}

pub fn pasted_draft_admissible(s: &State) -> bool {
    draft_admissible(s, true)
}

fn retained_draft_bytes(s: &State, ui: &Ui) -> usize {
    let mut seen = std::collections::HashSet::new();
    let mut bytes = s.composer.draft.retained_bytes(&mut seen);
    let entries = ui.entries.iter().chain(
        s.temporary
            .stashed_for_snapshot()
            .map(|stashed| &stashed.entry),
    );
    for entry in entries.clone() {
        bytes = bytes.saturating_add(entry.live_drafts_bytes(&mut seen));
        if let Some(cache) = &entry.cache {
            bytes = bytes.saturating_add(cache.draft_bytes(&mut seen));
        }
    }
    for saved in entries
        .filter_map(|entry| match &entry.saved {
            Tab::Workspace(saved) => Some(saved),
            Tab::Blank | Tab::SideCar(_) => None,
        })
        .chain(&ui.closed)
    {
        for text in saved
            .attachment_parts
            .values()
            .flat_map(SavedParts::pasted_payloads)
        {
            if seen.insert(std::sync::Arc::as_ptr(text) as *const u8 as usize) {
                bytes = bytes.saturating_add(text.len());
            }
        }
    }
    bytes
}

fn draft_admissible(s: &State, paste: bool) -> bool {
    let mut seen = std::collections::HashSet::new();
    let (mut files, mut bytes) = window_inline_usage_without_history(s, &mut seen, true);
    let (history_files, history_bytes) = s.prompt_history.unique_inline_usage(&mut seen);
    files = files.saturating_add(history_files);
    bytes = bytes.saturating_add(history_bytes);
    if files > MAX_WINDOW_DEVICE_FILES || bytes > MAX_DEVICE_BYTES {
        return false;
    }
    let Some(ui) = &s.workspace else { return true };
    let Some(id) = crate::workspace::state::active_session(s).or_else(|| {
        s.no_session_composer_active()
            .then_some(NO_SESSION_DRAFT_ID)
    }) else {
        return false;
    };
    let Some(Tab::Workspace(active)) = ui.entries.get(ui.active).map(|entry| &entry.saved) else {
        return false;
    };
    let distinct: std::collections::BTreeSet<_> = ui
        .entries
        .iter()
        .filter_map(|entry| match &entry.saved {
            Tab::Workspace(saved) => Some(saved),
            _ => None,
        })
        .chain(&ui.closed)
        .filter(|saved| same_project(active, saved))
        .flat_map(|saved| saved.attachment_drafts.iter().map(String::as_str))
        .chain([id])
        .collect();
    if distinct.len() > crate::workspace::MAX_DRAFTS {
        return false;
    }
    // Pasted text is kept in the live draft; the startup snapshot may shed it independently.
    if paste {
        // Leave room under the window's memory ceiling to expand and serialize a prompt.
        return retained_draft_bytes(s, ui)
            <= crate::workspace::memory_budget::Limits::default_for_platform().global_bytes / 2;
    }
    let mut snapshot = ui.snapshot();
    let Some(Tab::Workspace(saved)) = snapshot.tabs.get_mut(ui.active) else {
        return false;
    };
    saved.attachment_drafts.insert(id.into());
    if let Some(parts) = SavedParts::capture_with_previous(
        &s.composer.draft,
        s.composer.attachments_missing,
        &s.draft,
        saved.attachment_parts.get(id),
    ) {
        saved.attachment_parts.insert(id.into(), parts);
    }
    if !s.draft.text.is_empty() && !oversized(&s.draft.text) {
        saved.drafts.insert(id.into(), s.draft.text.clone());
    }
    crate::workspace::save_snapshot::prepare_draft_budget(&mut snapshot);
    if crate::workspace::encode(&snapshot).is_ok() {
        return true;
    }
    // Saving can shed pasted text without losing a newly attached file or reference.
    let mut shed = false;
    for tab in &mut snapshot.tabs {
        if let Tab::Workspace(saved) = tab {
            for parts in saved.attachment_parts.values_mut() {
                shed |= parts.discard_pasted_text();
            }
        }
    }
    shed && crate::workspace::encode(&snapshot).is_ok()
}
