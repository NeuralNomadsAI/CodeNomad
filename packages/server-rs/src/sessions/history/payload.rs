//! Streaming validation and deferred-media projection for window payloads.
use crate::sessions::{media, media_stream, user_files};
use axum::{
    Json,
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use serde_json::{Value, json};
pub(super) fn blocked(reason: &str) -> Response {
    Json(json!({"status":"blocked","reason":reason})).into_response()
}

fn detach_or_slice(body: Bytes, raw_range: std::ops::Range<usize>) -> Bytes {
    if body.len() > raw_range.len().saturating_add(4096) {
        Bytes::copy_from_slice(&body[raw_range])
    } else {
        body.slice(raw_range)
    }
}

fn decode_short_json_str(tok: &str) -> Option<std::borrow::Cow<'_, str>> {
    let bytes = tok.as_bytes();
    if bytes.len() >= 2 && bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"' {
        let inner = &tok[1..tok.len() - 1];
        if !inner.as_bytes().contains(&b'\\') {
            return Some(std::borrow::Cow::Borrowed(inner));
        }
        return serde_json::from_str::<String>(tok).ok().map(std::borrow::Cow::Owned);
    }
    None
}

fn valid_window_message_type(kind: &str) -> bool {
    matches!(
        kind,
        "user"
            | "assistant"
            | "system"
            | "synthetic"
            | "skill"
            | "shell"
            | "compaction"
            | "idle"
            | "agent-switched"
            | "model-switched"
            | "location-switched"
    )
}

/// Validates and optionally defers a `window` payload in place, without building a `serde_json::Value`
/// tree over `messages[*]` tool payloads or allocating a second 24 MiB copy: streaming schema checks,
/// `reference-v1` validation and deferred-media splicing.
pub(super) fn process_native_window_payload(
    mut body: Vec<u8>,
    id: &str,
    session: &str,
    reference: bool,
    defer: bool,
    current: impl Fn() -> bool + Copy,
) -> Result<(Bytes, bool), Response> {
    if !current() {
        return Err(blocked("unavailable"));
    }
    body.shrink_to_fit();
    if std::str::from_utf8(&body).is_err()
        || !crate::sessions::media_stream::validate_json_syntax_while(&body, current)
        || !current()
    {
        return Err(blocked("unavailable"));
    }
    let len = body.len();
    process_window_output(body, 0..len, id, session, reference, defer, current)
}

/// Image URIs to defer: start and end in the output, and the replacement.
type Patches = Vec<(usize, usize, String)>;

fn process_window_output(
    mut body: Vec<u8>,
    raw_range: std::ops::Range<usize>,
    id: &str,
    session: &str,
    reference: bool,
    defer: bool,
    current: impl Fn() -> bool + Copy,
) -> Result<(Bytes, bool), Response> {
    let (refs_valid, patches) = {
        let Ok(raw_str) = std::str::from_utf8(&body[raw_range.clone()]) else {
            return Err(blocked("unavailable"));
        };
        check_window_output(raw_str, id, session, reference, defer, current)?
    };
    if !patches.is_empty() {
        if !current() {
            return Err(blocked("unavailable"));
        }
        let Some(write_pos) = splice_patches(&mut body, raw_range, patches) else {
            return Err(blocked("unavailable"));
        };
        if reference && write_pos > 24 * 1024 * 1024 {
            return Err(blocked("unsupported_storage"));
        }
        body.truncate(write_pos);
        body.shrink_to_fit();
        return Ok((body.into(), refs_valid));
    }
    let raw_len = raw_range.len();
    if reference && raw_len > 24 * 1024 * 1024 {
        return Err(blocked("unsupported_storage"));
    }
    Ok((detach_or_slice(body.into(), raw_range), refs_valid))
}

/// The output's fields, `messages` left unparsed.
fn window_envelope(
    raw_str: &str,
    current: impl Fn() -> bool + Copy,
) -> Option<(serde_json::Map<String, Value>, Option<&str>)> {
    let mut envelope_map = serde_json::Map::new();
    let mut messages_raw: Option<&str> = None;
    let mut envelope_ok = true;
    media_stream::for_each_json_object_field_while(raw_str, current, |k, v| {
        if !envelope_ok {
            return;
        }
        if k == "\0" {
            envelope_ok = false;
        } else if k == "messages" {
            messages_raw = Some(v);
        } else if envelope_map.len() >= 32
            || v.len() > 8192
            || !media_stream::json_node_count_within(v.as_bytes(), 1024)
        {
            envelope_ok = false;
        } else if let Ok(val) = serde_json::from_str::<Value>(v) {
            envelope_map.insert(k.to_owned(), val);
        } else {
            envelope_ok = false;
        }
    })?;
    envelope_ok.then_some((envelope_map, messages_raw))
}

fn valid_window_envelope(envelope: serde_json::Map<String, Value>) -> bool {
    crate::sessions::contracts::valid(crate::sessions::contracts::get("window", true), &Value::Object(envelope))
}

/// The type and unparsed `files` of a message with a valid identity, type and creation time.
fn window_message(
    msg_str: &str,
    current: impl Fn() -> bool + Copy,
) -> Option<(std::borrow::Cow<'_, str>, Option<&str>)> {
    let (mut id_tok, mut type_tok, mut time_tok, mut files_tok) = (None, None, None, None);
    media_stream::for_each_json_object_field_while(msg_str, current, |k, v| match k {
        "id" => id_tok = Some(v),
        "type" => type_tok = Some(v),
        "time" => time_tok = Some(v),
        "files" => files_tok = Some(v),
        _ => {}
    })?;
    let (Some(id_tok), Some(type_tok), Some(time_tok)) = (id_tok, type_tok, time_tok) else {
        return None;
    };
    if id_tok.len() > 2048 || type_tok.len() > 128 {
        return None;
    }
    let id_str = decode_short_json_str(id_tok)?;
    let id_utf16 = if id_str.is_ascii() { id_str.len() } else { id_str.encode_utf16().count() };
    if !(1..=256).contains(&id_utf16) {
        return None;
    }
    let type_str = decode_short_json_str(type_tok)?;
    if !valid_window_message_type(type_str.as_ref()) {
        return None;
    }
    let mut created_tok = None;
    media_stream::for_each_json_object_field_while(time_tok, current, |k, v| {
        if k == "created" {
            created_tok = Some(v);
        }
    })?;
    let created_tok = created_tok.filter(|t| t.len() <= 64)?;
    serde_json::from_str::<serde_json::Number>(created_tok).ok()?;
    Some((type_str, files_tok))
}

/// Checks a `window` output; returns whether its `reference-v1` files hold and the image URIs
/// to defer.
fn check_window_output(
    raw_str: &str,
    id: &str,
    session: &str,
    reference: bool,
    defer: bool,
    current: impl Fn() -> bool + Copy,
) -> Result<(bool, Patches), Response> {
    let Some((mut envelope_map, messages_raw)) = window_envelope(raw_str, current) else {
        return Err(blocked("unavailable"));
    };
    if envelope_map.get("status").and_then(Value::as_str) != Some("window") {
        if messages_raw.is_some() {
            envelope_map.insert("messages".into(), Value::Null);
        }
        if !valid_window_envelope(envelope_map) {
            return Err(blocked("unavailable"));
        }
        return Ok((true, Vec::new()));
    }
    let user_files_marker = envelope_map.remove("userFiles");
    if user_files_marker.as_ref().is_some_and(|v| v.as_str() != Some(user_files::REFERENCE)) {
        return Err(blocked("unavailable"));
    }
    let mut refs_valid = !(reference && user_files_marker.is_none());
    let Some(messages_str) = messages_raw else {
        return Err(blocked("unavailable"));
    };
    let can_defer = defer
        && media::valid_id(id)
        && media::valid_id(session)
        && media_stream::may_contain_image_uri(messages_str.as_bytes());
    let (ws_enc, ses_enc) =
        if can_defer { (media::encode(id), media::encode(session)) } else { (String::new(), String::new()) };
    let raw_base = raw_str.as_ptr() as usize;
    let mut patches = Patches::new();
    let walked = media_stream::try_each_json_array_item(messages_str, 201, current, |index, msg_str| {
        if index >= 200 {
            return false;
        }
        let Some((type_str, files_tok)) = window_message(msg_str, current) else {
            return false;
        };
        if reference
            && type_str.as_ref() == "user"
            && let Some(files_tok) = files_tok
            && !media_stream::valid_reference_files(files_tok, user_files::FILE_COUNT)
        {
            // Defer rejecting invalid reference-v1 files until after `placement.current`
            // (matching TS `session-navigation.ts:86-91` so `blocked/conflict` takes priority).
            refs_valid = false;
        }
        if can_defer
            && type_str.as_ref() == "assistant"
            && msg_str.len() <= media::MESSAGE_LIMIT
            && let Some(item_patches) = media_stream::collect_item_patches(&ws_enc, &ses_enc, msg_str)
        {
            let msg_offset = msg_str.as_ptr() as usize - raw_base;
            for (start, end, replacement) in item_patches {
                patches.push((msg_offset + start, msg_offset + end, replacement));
            }
        }
        current()
    });
    // Individual message items were already validated above against the pinned
    // `window-output.json` item rules; validate the outer envelope via the pinned schema.
    if walked.is_none() {
        return Err(blocked("unavailable"));
    }
    envelope_map.insert("messages".into(), Value::Array(Vec::new()));
    if !valid_window_envelope(envelope_map) {
        return Err(blocked("unavailable"));
    }
    Ok((refs_valid, patches))
}

/// Writes each deferred URI over the data URI it replaces, inside `body` with no second buffer:
/// every replacement (`<= 4096` bytes) is strictly shorter than the `> 32 KiB` URI. Returns the
/// spliced length, `None` when a patch does not fit.
fn splice_patches(body: &mut [u8], raw_range: std::ops::Range<usize>, mut patches: Patches) -> Option<usize> {
    patches.sort_unstable_by_key(|(start, _, _)| *start);
    let base = raw_range.start;
    let raw_end = raw_range.end;
    let mut read_pos = base;
    let mut write_pos = 0usize;
    for (rel_start, rel_end, replacement) in patches {
        let start = base + rel_start;
        let end = base + rel_end;
        let rep = replacement.as_bytes();
        if start < read_pos || end > raw_end || rep.len() > end - start {
            return None;
        }
        let prefix_len = start - read_pos;
        if write_pos != read_pos && prefix_len > 0 {
            body.copy_within(read_pos..start, write_pos);
        }
        write_pos += prefix_len;
        body[write_pos..write_pos + rep.len()].copy_from_slice(rep);
        write_pos += rep.len();
        read_pos = end;
    }
    let tail_len = raw_end - read_pos;
    if write_pos != read_pos && tail_len > 0 {
        body.copy_within(read_pos..raw_end, write_pos);
    }
    Some(write_pos + tail_len)
}

#[test]
fn window_payload_direct_message_validation_matches_contract() {
    let valid_types = [
        "user",
        "assistant",
        "system",
        "synthetic",
        "skill",
        "shell",
        "compaction",
        "idle",
        "agent-switched",
        "model-switched",
        "location-switched",
    ];
    let accepts = |messages: Vec<Value>| {
        let output = json!({
            "status": "window",
            "messages": messages,
            "older": null,
            "newer": null,
            "resume": { "kind": "latest" },
            "latest": true
        });
        let body = serde_json::to_vec(&output).unwrap();
        process_native_window_payload(body, "w", "s", false, false, || true)
            .is_ok_and(|(bytes, _)| serde_json::from_slice::<Value>(&bytes).unwrap() == output)
    };

    let all_types: Vec<Value> = valid_types
        .iter()
        .enumerate()
        .map(|(idx, kind)| json!({"id": format!("msg_{idx}"), "type": kind, "time": {"created": idx + 1}}))
        .collect();
    assert!(accepts(all_types));

    // UTF-16 length boundary: 128 surrogate pairs = 256 UTF-16 units (max); 129 = 258 (rejected).
    assert!(accepts(vec![json!({"id": "🧪".repeat(128), "type": "user", "time": {"created": 1}})]));
    assert!(!accepts(vec![json!({"id": "🧪".repeat(129), "type": "user", "time": {"created": 1}})]));
    assert!(!accepts(vec![json!({"id": "", "type": "user", "time": {"created": 1}})]));
    assert!(!accepts(vec![json!({"id": "m1", "type": "unknown", "time": {"created": 1}})]));
    assert!(!accepts(vec![json!({"id": "m1", "type": "user", "time": {}})]));
    assert!(!accepts(vec![json!({"id": "m1", "type": "user", "time": {"created": "1"}})]));
    assert!(!accepts(vec![json!(null)]));

    let too_many: Vec<Value> =
        (0..201).map(|idx| json!({"id": format!("m_{idx}"), "type": "user", "time": {"created": idx}})).collect();
    assert!(!accepts(too_many));

    // Outer envelope schema remains enforced even with empty messages.
    let bad_envelope = serde_json::to_vec(&json!({
        "status": "invalid",
        "messages": [],
        "older": null,
        "newer": null,
        "resume": { "kind": "latest" },
        "latest": true
    }))
    .unwrap();
    assert!(process_native_window_payload(bad_envelope, "w", "s", false, false, || true).is_err());
}
