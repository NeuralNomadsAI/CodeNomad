use crate::history::valid_id;
use serde_json::Value;

const DOCS_PREFIX_TREE: &str =
    "https://github.com/NeuralNomadsAI/opencode-integrations/tree/main/integrations/";
const DOCS_PREFIX_BLOB: &str =
    "https://github.com/NeuralNomadsAI/opencode-integrations/blob/main/integrations/";
const DOCS_README_SUFFIX: &str = "/plugin/README.md";

pub fn valid_integration_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_lowercase()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

pub fn valid_docs_url(url: &str, id: &str) -> bool {
    if !valid_integration_id(id) {
        return false;
    }
    url.strip_prefix(DOCS_PREFIX_TREE) == Some(id)
        || url
            .strip_prefix(DOCS_PREFIX_BLOB)
            .and_then(|rest| rest.strip_suffix(DOCS_README_SUFFIX))
            == Some(id)
}

pub fn is_integration_refresh_event(event_type: &str) -> bool {
    if matches!(event_type, "plugin.updated" | "config.updated") {
        return true;
    }
    let Some(rest) = event_type.strip_prefix("rpc.neuralnomads.") else {
        return false;
    };
    let Some((id, suffix)) = rest.split_once('.') else {
        return false;
    };
    valid_integration_id(id) && matches!(suffix, "status_changed" | "hosts_changed")
}

pub(crate) fn session_stream_event(frame: &Value) -> Option<(&str, Option<&str>)> {
    if frame["type"] != "instance.event" {
        return None;
    }
    let id = frame["instanceId"].as_str().filter(|id| valid_id(id))?;
    let event_type = frame["event"]["type"].as_str()?;
    if is_integration_refresh_event(event_type) || event_type == "server.connected" {
        Some((id, None))
    } else if matches!(event_type, "session.updated" | "session.deleted") {
        let session = frame["event"]["data"]["sessionID"]
            .as_str()
            .filter(|ses| valid_id(ses))?;
        Some((id, Some(session)))
    } else {
        None
    }
}

pub(crate) fn change_event(frame: &Value) -> Option<(&str, Option<&str>)> {
    let kind = frame["type"].as_str()?;
    let id = frame["instanceId"].as_str().filter(|id| valid_id(id))?;
    match kind {
        "instance.eventStatus" if frame["status"] == "connected" => Some((id, None)),
        "instance.event" => {
            let event_type = frame["event"]["type"].as_str()?;
            if is_integration_refresh_event(event_type) || event_type == "server.connected" {
                Some((id, None))
            } else if matches!(
                event_type,
                "session.updated" | "session.deleted" | "session.moved"
            ) {
                let session = frame["event"]["data"]["sessionID"]
                    .as_str()
                    .filter(|ses| valid_id(ses))?;
                Some((id, Some(session)))
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(super) fn valid_directory(directory: &str) -> bool {
    crate::absolute_server_path(directory)
        && directory.trim() == directory
        && directory.len() <= 32_768
        && !directory.chars().any(char::is_control)
}

pub(super) fn valid_display(value: &str, max_chars: usize) -> bool {
    !value.is_empty()
        && value.chars().count() <= max_chars
        && !value
            .chars()
            .any(|ch| ch == '/' || ch == '\\' || ch.is_control())
}

pub(super) fn valid_plain_text(value: &str, max_chars: usize) -> bool {
    !value.is_empty() && value.chars().count() <= max_chars && !value.chars().any(char::is_control)
}

pub(super) fn valid_offer_id(value: &str) -> bool {
    (8..=64).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub(super) fn valid_session_id(value: &str) -> bool {
    value.starts_with("ses")
        && (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
