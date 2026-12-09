#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowFocus {
    Checkbox,
    Expand,
    Main,
    Status,
    Favorite,
    Rename,
    Copy,
    Reload,
    Archive,
    Delete,
    Overflow,
}

pub(super) fn parse_row_focus(focused: &str) -> Option<(&str, RowFocus)> {
    if matches!(
        focused,
        "session-rename-dialog"
            | "session-rename-input"
            | "session-rename-cancel"
            | "session-rename-confirm"
            | "session-rename-close"
            | "session-delete-dialog"
            | "session-delete-cancel"
            | "session-delete-confirm"
            | "session-select-all"
            | "session-bulk-delete"
            | "session-selection-clear"
            | "session-selection-actions"
    ) || focused.starts_with("session-rename-input/")
        || focused.starts_with("session-archive-filter")
        || focused.starts_with("session-sort-filter")
        || focused.starts_with("session-worktree-filter")
        || focused.starts_with("session-filter-")
        || focused.starts_with("session-archived-")
    {
        return None;
    }
    if let Some(id) = focused.strip_prefix("session-select-") {
        return (!id.is_empty()).then_some((id, RowFocus::Checkbox));
    }
    if let Some(id) = focused.strip_prefix("session-expand-") {
        return (!id.is_empty()).then_some((id, RowFocus::Expand));
    }
    if let Some(id) = focused.strip_prefix("session-status-") {
        return (!id.is_empty()).then_some((id, RowFocus::Status));
    }
    if let Some(id) = focused.strip_prefix("session-favorite-pin-") {
        let _ = id;
        return None;
    }
    if let Some(id) = focused.strip_prefix("session-favorite-") {
        return (!id.is_empty()).then_some((id, RowFocus::Favorite));
    }
    if let Some(id) = focused.strip_prefix("session-rename-") {
        return (!id.is_empty()).then_some((id, RowFocus::Rename));
    }
    if let Some(id) = focused.strip_prefix("session-copy-") {
        return (!id.is_empty()).then_some((id, RowFocus::Copy));
    }
    if let Some(id) = focused.strip_prefix("session-reload-") {
        return (!id.is_empty()).then_some((id, RowFocus::Reload));
    }
    if let Some(id) = focused.strip_prefix("session-archive-") {
        return (!id.is_empty()).then_some((id, RowFocus::Archive));
    }
    if let Some(id) = focused.strip_prefix("session-delete-") {
        return (!id.is_empty()).then_some((id, RowFocus::Delete));
    }
    if let Some(rest) = focused.strip_prefix("session-actions-")
        && let Some(id) = rest.strip_suffix(":trigger")
    {
        return (!id.is_empty()).then_some((id, RowFocus::Overflow));
    }
    if let Some(id) = focused.strip_prefix("session-") {
        if id.is_empty()
            || matches!(
                focused,
                "session-new"
                    | "session-search"
                    | "session-search-toggle"
                    | "session-search-bar"
                    | "session-list"
                    | "session-title"
                    | "session-create"
                    | "session-create-form"
                    | "session-header"
                    | "session-header-status"
                    | "session-stack"
            )
            || focused.starts_with("session-search-")
            || focused.starts_with("session-row-")
            || focused.starts_with("session-status-")
            || focused.starts_with("session-actions-")
            || focused.starts_with("session-expand-")
            || focused.starts_with("session-favorite-pin-")
        {
            return None;
        }
        return Some((id, RowFocus::Main));
    }
    None
}

pub(in crate::shell) fn parse_row_focus_id(focused: &str) -> Option<&str> {
    parse_row_focus(focused).map(|(id, _)| id)
}
