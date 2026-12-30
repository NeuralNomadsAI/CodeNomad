use super::{
    AnchorMissing, HistoryUnavailable, MAX_BYTES, MESSAGE_BYTES, Page, ResidentLimit, Result, Row,
    WINDOW_BYTES,
    bounds::{bound_window_rows, check, trim_window},
    valid_id,
};
use crate::{Message, agent_permissions::truncate_utf8};
use serde_json::Value;
use std::{collections::HashSet, sync::Arc};

const MAX_SHELL_BODY_BYTES: usize = 32 * 1024;

fn decode_message_parts(v: &Value, parts: Vec<crate::content::Part>) -> Result<Message> {
    let id = v["id"]
        .as_str()
        .filter(|id| valid_id(id))
        .ok_or("invalid message id")?;
    let role = v["type"].as_str().ok_or("missing message type")?;
    let body = match role {
        "user" => v["text"].as_str().ok_or("invalid native user text")?.into(),
        "system" => v["text"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| crate::content::text_body(&parts)),
        "compaction" => v["summary"]
            .as_str()
            .or_else(|| v["error"]["message"].as_str())
            .unwrap_or_default()
            .into(),
        "shell" => {
            let command = v["command"].as_str().unwrap_or_default();
            let output = v["output"]["output"]
                .as_str()
                .or_else(|| v["output"].as_str())
                .unwrap_or_default();
            let mut body = match (command.is_empty(), output.is_empty()) {
                (false, false) => {
                    let cmd_limit = MAX_SHELL_BODY_BYTES.saturating_sub(3);
                    let prefix = format!("$ {}\n", truncate_utf8(command, cmd_limit).0);
                    let remaining = MAX_SHELL_BODY_BYTES.saturating_sub(prefix.len());
                    format!("{prefix}{}", truncate_utf8(output, remaining).0)
                }
                (true, false) => truncate_utf8(output, MAX_SHELL_BODY_BYTES).0.into(),
                (false, true) => truncate_utf8(command, MAX_SHELL_BODY_BYTES).0.into(),
                (true, true) => String::new(),
            };
            body.shrink_to_fit();
            body
        }
        _ => crate::content::text_body(&parts),
    };
    Ok(Message {
        id: id.into(),
        role: role.into(),
        completed: role == "user"
            || !v["time"]["completed"].is_null()
            || (role == "shell" && v["status"].as_str().is_some_and(|s| s != "running")),
        body,
        usage: (role == "assistant")
            .then(|| crate::content::Usage::decode(v))
            .flatten(),
        parts,
    })
}

pub fn decode_message(v: &Value) -> Result<Message> {
    let parts = crate::content::decode(v)?;
    decode_message_parts(v, parts)
}

fn decode_window_message(v: &Value) -> Result<Message> {
    let mut row = match decode_message(v) {
        Ok(message) => message,
        Err(error) if error.is::<ResidentLimit>() => {
            let parts = crate::content::decode_bounded(v, MAX_BYTES)?;
            decode_message_parts(v, parts)?
        }
        Err(error) => return Err(error),
    };
    if matches!(
        row.role.as_str(),
        "system" | "synthetic" | "compaction" | "idle"
    ) {
        row.parts.extend(crate::content::notice_gap(v));
    }
    Ok(row)
}

fn cursor_fits(v: &Value) -> bool {
    struct Cap(usize);
    impl std::io::Write for Cap {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0 = self
                .0
                .checked_sub(buf.len())
                .ok_or(std::io::ErrorKind::FileTooLarge)?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    serde_json::to_writer(Cap(4096), v).is_ok()
}

pub(crate) fn cursor(v: &Value, kind: &str) -> Result<Option<Value>> {
    if v.is_null() {
        return Ok(None);
    }
    if v["kind"] != kind || !v["messageID"].as_str().is_some_and(valid_id) || !cursor_fits(v) {
        return Err("invalid history cursor".into());
    }
    Ok(Some(v.clone()))
}

pub fn decode(v: Value) -> Result<Page> {
    decode_target(v, &Value::Null)
}

pub(crate) fn decode_target(v: Value, target: &Value) -> Result<Page> {
    if v["status"] == "blocked" && v["reason"] == "anchor_missing" {
        return Err(AnchorMissing.into());
    }
    if v["status"] == "blocked" && v["reason"] == "unavailable" {
        return Err(HistoryUnavailable.into());
    }
    if v["status"] != "window" {
        return Err("history unavailable or anchor changed".into());
    }
    let native = v["messages"]
        .as_array()
        .filter(|rows| rows.len() <= 200)
        .ok_or("invalid history window")?;
    let mut window_bytes = 0;
    let mut seen_ids = HashSet::with_capacity(native.len());
    for row in native {
        let bytes = stored_size(row)?;
        window_bytes += bytes;
        if bytes > MESSAGE_BYTES || window_bytes > WINDOW_BYTES {
            return Err("native history window exceeds its bound".into());
        }
        let id = row["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or("invalid message id")?;
        if !seen_ids.insert(id) {
            return Err("duplicate native row".into());
        }
    }
    let mut rows = native
        .iter()
        .map(|value| decode_window_message(value).map(Arc::new))
        .collect::<Result<Vec<_>>>()?;
    let mut running = false;
    for row in native {
        if row["type"] == "assistant" {
            running = row["time"]["completed"].is_null();
        }
        if row["type"] == "idle" {
            running = false;
        }
    }
    let mut newer = cursor(&v["newer"], "after")?;
    if v["latest"].as_bool() != Some(newer.is_none()) {
        return Err("inconsistent latest marker".into());
    }
    let mut older = cursor(&v["older"], "before")?;
    // The wire window has a fixed size. Keep a smaller contiguous reader window
    // around the requested row; a single large native row must remain readable.
    if !rows.is_empty() {
        let anchor = target["messageID"]
            .as_str()
            .and_then(|id| rows.iter().position(|row| row.id == id))
            .unwrap_or_else(|| match target["kind"].as_str() {
                Some("oldest" | "after") => 0,
                _ => rows.len() - 1,
            });
        let bias_older = !matches!(target["kind"].as_str(), Some("oldest" | "after"));
        let (start, end) = trim_window(&rows, anchor, bias_older, &target["kind"]);
        if end < rows.len() {
            newer = Some(serde_json::json!({"kind":"after","messageID":rows[end - 1].id}));
        }
        if start > 0 {
            older = Some(serde_json::json!({"kind":"before","messageID":rows[start].id}));
        }
        rows.truncate(end);
        rows.drain(..start);
        bound_window_rows(&mut rows);
    }
    check(&rows)?;
    Ok(Page {
        rows,
        older,
        newer,
        running,
        user_file_references: v["userFiles"] == crate::attachments::USER_FILES_REFERENCE,
    })
}

/// Decodes a descending native `GET /api/session/:id/message?limit=N&order=desc` tail response
/// into chronological ascending rows plus whether older history exists behind the tail.
pub(crate) fn decode_tail_messages(mut v: Value, limit: usize) -> Result<(Vec<Row>, bool)> {
    let native = v["data"]
        .as_array_mut()
        .filter(|rows| rows.len() <= limit)
        .ok_or("invalid message tail")?;
    let sizes = native.iter().map(stored_size).collect::<Result<Vec<_>>>()?;
    // An oversized message is left out alone: the others are shown.
    let mut fits = sizes.iter().map(|bytes| *bytes <= MESSAGE_BYTES);
    native.retain(|_| fits.next() == Some(true));
    let kept = sizes.iter().filter(|bytes| **bytes <= MESSAGE_BYTES);
    if kept.sum::<usize>() > WINDOW_BYTES {
        return Err("native message tail exceeds its bound".into());
    }
    let mut seen_ids = HashSet::with_capacity(native.len());
    for row in native.iter() {
        let id = row["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or("invalid message id")?;
        if !seen_ids.insert(id) {
            return Err("duplicate native row".into());
        }
    }
    let mut rows: Vec<Row> = native
        .iter()
        .rev()
        .map(|value| decode_window_message(value).map(Arc::new))
        .collect::<Result<Vec<_>>>()?;
    let mut has_older = v["cursor"]["next"]
        .as_str()
        .is_some_and(|cursor| !cursor.is_empty());
    if !rows.is_empty() {
        let (start, end) = trim_window(&rows, rows.len() - 1, true, &serde_json::json!("latest"));
        if start > 0 {
            has_older = true;
        }
        rows.truncate(end);
        rows.drain(..start);
        bound_window_rows(&mut rows);
    }
    check(&rows)?;
    Ok((rows, has_older))
}

struct StoredFields<'a>(&'a serde_json::Map<String, Value>);

impl serde::Serialize for StoredFields<'_> {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let len = self
            .0
            .len()
            .saturating_sub(usize::from(self.0.contains_key("id")))
            .saturating_sub(usize::from(self.0.contains_key("type")));
        let mut map = serializer.serialize_map(Some(len))?;
        for (key, value) in self.0 {
            if key != "id" && key != "type" {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}

pub(super) fn stored_size(row: &Value) -> Result<usize> {
    struct Count(usize);
    impl std::io::Write for Count {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0 += bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let fields = row.as_object().ok_or("invalid native history row")?;
    // Source counts the stored projection before adding the database row's identity.
    let mut count = Count(0);
    serde_json::to_writer(&mut count, &StoredFields(fields))?;
    Ok(count.0)
}
