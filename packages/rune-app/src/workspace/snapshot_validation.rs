use serde_json::Value;

use super::{
    Error, MAX_DRAFT, MAX_DRAFTS, MAX_EXPANDED_SESSIONS, MAX_PANEL_WIDTH, MAX_PROJECT_NAME,
    MAX_SAFE, MAX_SAVED_ARCHIVES, MAX_SEEN_INTERRUPTIONS, MAX_STRINGS, MAX_TABS, Snapshot, Tab,
};

fn valid_project_name(name: &str) -> bool {
    !name.is_empty()
        && name == name.trim()
        && !name.chars().any(char::is_control)
        && codenomad_client::within_utf16_units(name, MAX_PROJECT_NAME)
}

pub(super) fn normalize_project_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    valid_project_name(trimmed).then(|| trimmed.to_owned())
}

pub(super) fn decode_project_name(value: Option<&Value>) -> Option<String> {
    value?.as_str().and_then(normalize_project_name)
}

pub(super) fn project_name_drop_order(snapshot: &Snapshot) -> Vec<usize> {
    let tab_count = snapshot.tabs.len();
    let active = snapshot.active;
    (0..tab_count)
        .filter(|&index| Some(index) != active)
        .chain(active.into_iter().filter(|&index| index < tab_count))
        .collect()
}

pub(super) fn drop_excess_project_names(snapshot: &mut Snapshot) -> Result<(), Error> {
    if snapshot_string_units(snapshot)? <= MAX_STRINGS {
        return Ok(());
    }
    for index in project_name_drop_order(snapshot) {
        let changed = match &mut snapshot.tabs[index] {
            Tab::Workspace(saved) => saved.project_name.take().is_some(),
            Tab::Blank | Tab::SideCar(_) => false,
        };
        if changed && snapshot_string_units(snapshot)? <= MAX_STRINGS {
            break;
        }
    }
    Ok(())
}

pub(super) fn validate(snapshot: &Snapshot) -> Result<(), Error> {
    if snapshot_string_units(snapshot)? > MAX_STRINGS {
        return Err(Error::Limit);
    }
    Ok(())
}

pub(super) fn snapshot_string_units(snapshot: &Snapshot) -> Result<usize, Error> {
    if snapshot.revision > MAX_SAFE
        || snapshot.saved_at > MAX_SAFE
        || snapshot.tabs.len() > MAX_TABS + MAX_SAVED_ARCHIVES
    {
        return Err(Error::Limit);
    }
    if snapshot
        .panel_widths
        .iter()
        .zip(rune_theme_codenomad::shell::PANEL_MIN)
        .any(|(width, min)| {
            width.is_some_and(|width| f32::from(width) < min || width > MAX_PANEL_WIDTH)
        })
    {
        return Err(Error::Limit);
    }
    let open_tabs = snapshot
        .tabs
        .iter()
        .take_while(|tab| !matches!(tab, Tab::Workspace(w) if w.view.archived_for_prompt_receipts))
        .count();
    if open_tabs > MAX_TABS
        || snapshot.tabs.len() - open_tabs > MAX_SAVED_ARCHIVES
        || snapshot.tabs[open_tabs..]
            .iter()
            .any(|tab| !matches!(tab, Tab::Workspace(w) if w.view.archived_for_prompt_receipts))
    {
        return Err(Error::Limit);
    }
    match snapshot.active {
        None if open_tabs == 0 => {}
        Some(index) if index < open_tabs => {}
        _ => return Err(Error::Malformed),
    }
    let mut remaining = usize::MAX;
    let mut pending_prompts = 0;
    for tab in &snapshot.tabs {
        if let Tab::SideCar(id) = tab {
            take(id, 512, false, &mut remaining)?;
            if !safe_key(id) || id.chars().any(char::is_control) {
                return Err(Error::Malformed);
            }
        }
        let Tab::Workspace(workspace) = tab else {
            continue;
        };
        if workspace.occurrence >= MAX_TABS as u64
            || workspace.drafts.len() > MAX_DRAFTS
            || workspace.attachment_drafts.len() > MAX_DRAFTS
            || workspace.view.seen_interruptions.len() > MAX_SEEN_INTERRUPTIONS
            || workspace.view.expanded_session_ids.len() > MAX_EXPANDED_SESSIONS
            || workspace.view.pending_prompts.len() > MAX_DRAFTS
        {
            return Err(Error::Limit);
        }
        take(&workspace.folder, 4096, false, &mut remaining)?;
        if !codenomad_client::absolute_server_path(&workspace.folder) {
            return Err(Error::Malformed);
        }
        if let Some(name) = &workspace.project_name {
            take(name, MAX_PROJECT_NAME, false, &mut remaining)?;
            if !valid_project_name(name) {
                return Err(Error::Malformed);
            }
        }
        if let Some(id) = &workspace.backend_id {
            take(id, 64, false, &mut remaining)?;
            if id == "local" || !safe_key(id) || !id.bytes().all(id_character) {
                return Err(Error::Malformed);
            }
        } else if workspace.server_id.is_some() {
            return Err(Error::Malformed);
        }
        for id in [
            &workspace.server_id,
            &workspace.workspace_id,
            &workspace.active_session_id,
            &workspace.view.restore_parent_session,
        ]
        .into_iter()
        .flatten()
        {
            take(id, 512, false, &mut remaining)?;
            if !safe_key(id) {
                return Err(Error::Malformed);
            }
        }
        for (id, text) in &workspace.drafts {
            take(id, 256, false, &mut remaining)?;
            if !draft_id(id) {
                return Err(Error::Malformed);
            }
            take(text, MAX_DRAFT, true, &mut remaining)?;
        }
        for id in &workspace.attachment_drafts {
            take(id, 256, false, &mut remaining)?;
            if !draft_id(id) {
                return Err(Error::Malformed);
            }
        }
        for id in &workspace.view.expanded_session_ids {
            take(id, 256, false, &mut remaining)?;
            if !valid_expansion_id(id) {
                return Err(Error::Malformed);
            }
        }
        for (id, &boundary) in &workspace.view.seen_interruptions {
            take(id, 256, false, &mut remaining)?;
            if !safe_key(id) {
                return Err(Error::Malformed);
            }
            if boundary > MAX_SAFE {
                return Err(Error::Limit);
            }
        }
        for (session, prompt) in &workspace.view.pending_prompts {
            pending_prompts += 1;
            take(session, 514, false, &mut remaining)?;
            take(&prompt.id, 256, false, &mut remaining)?;
            if let Some(fingerprint) = &prompt.draft_fingerprint {
                take(fingerprint, 16, false, &mut remaining)?;
                if fingerprint.len() != 16 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(Error::Malformed);
                }
            }
            if !codenomad_client::history::valid_id(session)
                || !safe_key(session)
                || session.starts_with("__")
                || !codenomad_client::history::valid_id(&prompt.id)
            {
                return Err(Error::Malformed);
            }
        }
        for (id, command) in &workspace.view.pending_commands {
            pending_prompts += 1;
            take(id, 256, false, &mut remaining)?;
            take(&command.session, 256, false, &mut remaining)?;
            take(&command.fingerprint, 64, false, &mut remaining)?;
            if let Some(fingerprint) = &command.draft_fingerprint {
                take(fingerprint, 16, false, &mut remaining)?;
                if fingerprint.len() != 16 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(Error::Malformed);
                }
            }
            if !codenomad_client::history::valid_id(id)
                || !codenomad_client::history::valid_id(&command.session)
                || command.fingerprint.len() != 64
                || !command.fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err(Error::Malformed);
            }
        }
        if workspace.view.shell_drafts.len() > MAX_DRAFTS {
            return Err(Error::Limit);
        }
        for id in &workspace.view.shell_drafts {
            take(id, 256, false, &mut remaining)?;
            if !draft_id(id) {
                return Err(Error::Malformed);
            }
        }
        if let Some(file) = &workspace.view.open_file {
            take(&file.directory, 4096, false, &mut remaining)?;
            if !codenomad_client::absolute_server_path(&file.directory)
                || file.directory.chars().any(char::is_control)
            {
                return Err(Error::Malformed);
            }
            take(&file.path, 4096, false, &mut remaining)?;
            if file.path.chars().any(char::is_control) {
                return Err(Error::Malformed);
            }
        }
        if workspace
            .attachment_parts
            .iter()
            .any(|(id, parts)| !workspace.attachment_drafts.contains(id) || !parts.valid())
        {
            return Err(Error::Malformed);
        }
    }
    if pending_prompts > MAX_DRAFTS {
        return Err(Error::Limit);
    }
    Ok(usize::MAX - remaining)
}

fn take(value: &str, max: usize, empty: bool, remaining: &mut usize) -> Result<(), Error> {
    let len = value.encode_utf16().count();
    if len > max || len > *remaining {
        return Err(Error::Limit);
    }
    if !empty && value.trim().is_empty() {
        return Err(Error::Malformed);
    }
    *remaining -= len;
    Ok(())
}

pub(super) fn valid_expansion_id(id: &str) -> bool {
    safe_key(id) && codenomad_client::history::valid_id(id)
}

pub(super) fn safe_key(value: &str) -> bool {
    !matches!(value, "__proto__" | "constructor" | "prototype")
}

pub(super) fn id_character(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')
}

pub(crate) const NO_SESSION_DRAFT_ID: &str = "__no_session_draft__";
pub(crate) const RECOVERED_DRAFT_PREFIX: &str = "__recovered_draft__";

/// Read-compatibility predicate matching Solid's `isRecoveredDraftId` (`local-draft-ids.ts`).
pub(crate) fn is_recovered_draft_id(value: &str) -> bool {
    value
        .strip_prefix(RECOVERED_DRAFT_PREFIX)
        .is_some_and(|tail| {
            tail.len() == 36
                && tail
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-')
        })
}

/// Strict lowercase `8-4-4-4-12` UUID check used when generating new recovered draft IDs.
pub(crate) fn is_uuid_recovered_draft_id(value: &str) -> bool {
    value
        .strip_prefix(RECOVERED_DRAFT_PREFIX)
        .is_some_and(|tail| {
            tail.len() == 36
                && tail.bytes().enumerate().all(|(idx, b)| {
                    if matches!(idx, 8 | 13 | 18 | 23) {
                        b == b'-'
                    } else {
                        b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                    }
                })
        })
}

pub(crate) fn is_local_draft_id(value: &str) -> bool {
    value == NO_SESSION_DRAFT_ID || is_recovered_draft_id(value)
}

pub(super) fn draft_id(value: &str) -> bool {
    if !safe_key(value) {
        return false;
    }
    if value == NO_SESSION_DRAFT_ID {
        return true;
    }
    if value.starts_with(RECOVERED_DRAFT_PREFIX) {
        return is_recovered_draft_id(value);
    }
    !value.is_empty() && value.len() <= 256 && value.bytes().all(id_character)
}
