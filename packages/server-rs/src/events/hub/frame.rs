use std::{borrow::Borrow, fmt, ops::Deref, sync::Arc};

use serde_json::Value;

/// Shared immutable SSE frame payload backed by `Arc<str>` so multi-subscriber fan-out
/// never clones the serialized JSON text per recipient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FrameText(Arc<str>);

impl FrameText {
    #[cfg(test)]
    pub fn ptr_eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl From<Arc<str>> for FrameText {
    fn from(text: Arc<str>) -> Self {
        Self(text)
    }
}

impl From<String> for FrameText {
    fn from(text: String) -> Self {
        Self(Arc::from(text))
    }
}

impl Deref for FrameText {
    type Target = str;

    fn deref(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for FrameText {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl AsRef<[u8]> for FrameText {
    fn as_ref(&self) -> &[u8] {
        self.0.as_bytes()
    }
}

impl Borrow<str> for FrameText {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl PartialEq<str> for FrameText {
    fn eq(&self, other: &str) -> bool {
        &*self.0 == other
    }
}

impl PartialEq<&str> for FrameText {
    fn eq(&self, other: &&str) -> bool {
        &*self.0 == *other
    }
}

impl PartialEq<String> for FrameText {
    fn eq(&self, other: &String) -> bool {
        &*self.0 == other.as_str()
    }
}

impl fmt::Display for FrameText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Fold {
    /// Concatenate this string field of the native event's data (volatile deltas).
    Append(&'static str),
    /// The later event carries the whole state.
    Replace,
    /// Union of `workspace.filesChanged` changes.
    Changes,
}

pub(super) struct Frame {
    pub(super) text: Arc<str>,
    /// Workspace of a native (`instance.event`) frame: what a targeted resync re-reads.
    pub(super) workspace: Option<String>,
    /// Ordering domain: frames fold only into the latest queued frame of their scope; a
    /// frame without one (status, lifecycle) is a barrier no later frame folds across.
    pub(super) scope: Option<Arc<str>>,
    pub(super) fold: Option<(Arc<str>, Fold)>,
}

impl Frame {
    pub(super) fn new(value: &Value) -> Self {
        Self::new_with_text(value, None)
    }

    pub(super) fn new_with_text(value: &Value, text: Option<String>) -> Self {
        let (workspace, scope, fold) = classify(value);
        let text = Arc::from(text.unwrap_or_else(|| value.to_string()));
        Frame { text, workspace, scope, fold }
    }

    pub(super) fn new_instance_event(ws: &str, event: &Value, raw_event: Option<&str>) -> Self {
        let (workspace, scope, fold) = classify_instance_event(ws, event);
        let text = instance_event_text(ws, event, raw_event);
        Frame { text, workspace, scope, fold }
    }
}

fn instance_event_text(ws: &str, event: &Value, raw_event: Option<&str>) -> Arc<str> {
    const PREFIX: &str = r#"{"event":"#;
    const MID: &str = r#","instanceId":""#;
    const SUFFIX: &str = r#"","type":"instance.event"}"#;
    match raw_event {
        Some(raw) => {
            let mut out = String::with_capacity(PREFIX.len() + raw.len() + MID.len() + ws.len() + SUFFIX.len());
            out.push_str(PREFIX);
            out.push_str(raw);
            out.push_str(MID);
            out.push_str(ws);
            out.push_str(SUFFIX);
            Arc::from(out)
        }
        None => {
            let mut buf = Vec::with_capacity(PREFIX.len() + 128 + MID.len() + ws.len() + SUFFIX.len());
            buf.extend_from_slice(PREFIX.as_bytes());
            serde_json::to_writer(&mut buf, event).expect("serde_json::Value serialization cannot fail");
            buf.extend_from_slice(MID.as_bytes());
            buf.extend_from_slice(ws.as_bytes());
            buf.extend_from_slice(SUFFIX.as_bytes());
            let out = String::from_utf8(buf).expect("serde_json writes valid UTF-8");
            Arc::from(out)
        }
    }
}

fn classify_instance_event(ws: &str, event: &Value) -> (Option<String>, Option<Arc<str>>, Option<(Arc<str>, Fold)>) {
    let data = &event["data"];
    let native = event["type"].as_str().unwrap_or_default();
    let Some(session) = data["sessionID"].as_str() else {
        return (Some(ws.to_owned()), None, None);
    };
    let part = |k: &str| Arc::<str>::from(format!("{native}\0{}\0{}", data["assistantMessageID"], data[k]));
    let fold = match native {
        "session.text.delta" | "session.reasoning.delta" => Some((part("ordinal"), Fold::Append("delta"))),
        "session.tool.input.delta" => Some((part("id"), Fold::Append("delta"))),
        "session.compaction.delta" => Some((Arc::from(native), Fold::Append("text"))),
        "session.tool.progress" => Some((part("id"), Fold::Replace)),
        "session.usage.updated" => Some((Arc::from(native), Fold::Replace)),
        _ => None,
    };
    let fold = fold
        .filter(|(_, how)| event.get("durable").is_none() && !matches!(how, Fold::Append(f) if !data[*f].is_string()));
    (Some(ws.to_owned()), Some(Arc::from(format!("{ws}\0{session}"))), fold)
}

fn classify(v: &Value) -> (Option<String>, Option<Arc<str>>, Option<(Arc<str>, Fold)>) {
    let ty = v["type"].as_str().unwrap_or_default();
    if ty == "instance.event" {
        let Some(ws) = v["instanceId"].as_str() else {
            return (None, None, None);
        };
        return classify_instance_event(ws, &v["event"]);
    }
    let key = match ty {
        "workspace.filesChanged" | "workspace.worktreesChanged" => format!("{ty}\0{}", v["workspaceId"]),
        "instance.dataChanged" => format!("{ty}\0{}", v["instanceId"]),
        "memory.changed" => ty.to_owned(),
        // Panel invalidations carry only the target identity, not a whole-owner snapshot.
        "storage.stateChanged" if matches!(v["owner"].as_str(), Some("panelScriptNotes" | "panelPluginData")) => {
            format!("{ty}\0{}\0{}", v["owner"], v["value"])
        }
        _ if ty.starts_with("storage.") => format!("{ty}\0{}", v["owner"]),
        _ => return (None, None, None),
    };
    let how = if ty == "workspace.filesChanged" { Fold::Changes } else { Fold::Replace };
    let key: Arc<str> = Arc::from(key);
    (None, Some(Arc::clone(&key)), Some((key, how)))
}

pub(super) enum FoldSource<'a> {
    Envelope(&'a Value),
    InstanceEvent(&'a Value),
}

impl<'a> FoldSource<'a> {
    pub(super) fn append_delta(&self, field: &str) -> Option<&'a str> {
        match self {
            Self::Envelope(v) => v["event"]["data"][field].as_str(),
            Self::InstanceEvent(event) => event["data"][field].as_str(),
        }
    }

    pub(super) fn changes(&self) -> Option<&'a Vec<Value>> {
        match self {
            Self::Envelope(v) => v["changes"].as_array(),
            Self::InstanceEvent(_) => None,
        }
    }
}

/// Exact byte length of `s` when serialized as JSON string content by `serde_json` (excluding quotes).
pub(super) fn json_string_content_len(s: &str) -> usize {
    let mut len = s.len();
    for &b in s.as_bytes() {
        if b < 0x20 {
            len += match b {
                b'\x08' | b'\x0c' | b'\n' | b'\r' | b'\t' => 1,
                _ => 5,
            };
        } else if b == b'"' || b == b'\\' {
            len += 1;
        }
    }
    len
}
