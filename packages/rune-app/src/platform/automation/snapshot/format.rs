//! ARIA role classification and text normalization helpers for accessibility snapshots.
use rune::rune_json::Value;

const STRING_LIMIT: usize = 120;

pub(super) fn is_transparent_role(role: &str) -> bool {
    matches!(
        role,
        "window"
            | "root-web-area"
            | "generic"
            | "none"
            | "presentation"
            | "paragraph"
            | "group"
            | "code"
            | "blockquote"
            | "figure"
    )
}

pub(super) fn is_decorative_role(role: &str) -> bool {
    matches!(role, "image" | "canvas" | "svg-root")
}

pub(super) fn is_field_role(role: &str) -> bool {
    matches!(role, "textbox" | "searchbox" | "spinbutton")
}

pub(super) fn is_interactive_role(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "link"
            | "textbox"
            | "searchbox"
            | "combobox"
            | "checkbox"
            | "radio"
            | "switch"
            | "slider"
            | "spinbutton"
            | "tab"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "option"
            | "treeitem"
            | "listbox"
    )
}

pub(super) fn is_name_from_contents(role: &str) -> bool {
    matches!(
        role,
        "button"
            | "link"
            | "tab"
            | "option"
            | "menuitem"
            | "menuitemcheckbox"
            | "menuitemradio"
            | "treeitem"
            | "heading"
            | "cell"
            | "gridcell"
            | "columnheader"
            | "rowheader"
            | "checkbox"
            | "radio"
            | "switch"
            | "tooltip"
    )
}

pub(super) fn clean_text(value: Option<&Value>) -> String {
    let Some(value) = value else {
        return String::new();
    };
    let raw = if let Some(s) = value.as_str() {
        s.to_owned()
    } else if let Some(n) = value.as_f64().filter(|n| n.is_finite()) {
        n.to_string()
    } else {
        return String::new();
    };
    collapse_whitespace(&raw)
}

fn collapse_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub(super) fn clip(value: &str) -> String {
    let mut chars = value.chars();
    let collected: String = chars.by_ref().take(STRING_LIMIT).collect();
    if chars.next().is_some() {
        let mut prefix: String = collected.chars().take(STRING_LIMIT - 1).collect();
        prefix.push('…');
        prefix
    } else {
        collected
    }
}

pub(crate) fn normalize(value: &str) -> String {
    collapse_whitespace(value).to_lowercase()
}

pub(super) fn quote(value: &str) -> String {
    Value::from(value).to_string()
}
