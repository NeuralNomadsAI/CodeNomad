//! Streaming validation and deferred-media projection for history RPC payloads.
use crate::sessions::{media, user_files};
use axum::{
    Json,
    http::StatusCode as Status,
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use serde_json::{Value, json, value::RawValue};
pub(super) struct EnvelopeSlices<'a> {
    pub(super) output: Option<&'a str>,
    pub(super) tag: Option<&'a str>,
    pub(super) kind: Option<&'a str>,
}

/// Extracts top-level RPC envelope fields in O(1) memory (stripping an optional UTF-8 BOM and
/// strictly validating full JSON syntax) so an adversarial 20 MiB escaped unknown key never
/// allocates a Serde unescape buffer and malformed ignored fields are still rejected.
pub(super) fn parse_envelope(bytes: &[u8], current: impl Fn() -> bool + Copy) -> Option<EnvelopeSlices<'_>> {
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    if !crate::sessions::media_stream::validate_json_syntax_while(text.as_bytes(), current) || !current() {
        return None;
    }
    let mut out = EnvelopeSlices { output: None, tag: None, kind: None };
    crate::sessions::media_stream::for_each_json_object_field_while(text, current, |k, v| match k {
        "output" => out.output = Some(v),
        "_tag" => out.tag = Some(v),
        "type" => out.kind = Some(v),
        _ => {}
    })?;
    current().then_some(out)
}

pub(super) fn raw_str_eq(raw: Option<&str>, expected: &str) -> bool {
    raw.is_some_and(|text| {
        let text = text.trim();
        text.len() <= 128 && serde_json::from_str::<String>(text).ok().as_deref() == Some(expected)
    })
}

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

/// Validates and optionally defers a `window` RPC output in-place inside `body: Vec<u8>` without
/// building a `serde_json::Value` tree over `messages[*]` tool payloads or allocating a second
/// 24 MiB copy, so valid windows with millions of numeric samples never amplify memory or trip a
/// node cap.
fn process_window_payload(
    status: Status,
    body: Vec<u8>,
    id: &str,
    session: &str,
    reference: bool,
    defer: bool,
    current: impl Fn() -> bool + Copy,
) -> Result<(Bytes, bool), Response> {
    let raw_range = {
        let Some(envelope) = parse_envelope(&body, current) else { return Err(blocked("unavailable")) };
        let Some(raw_str) = envelope.output else { return Err(blocked("unavailable")) };
        if !status.is_success() {
            return Err(blocked("unavailable"));
        }
        let raw_bytes = raw_str.as_bytes();
        let offset = raw_bytes.as_ptr() as usize - body.as_ptr() as usize;
        offset..offset + raw_bytes.len()
    };
    process_window_output(body, raw_range, id, session, reference, defer, current)
}

/// Validates and optionally defers a native `window` JSON payload directly (no RPC envelope)
/// using the exact same streaming schema checks, `reference-v1` validation and deferred-media
/// splicing as `process_history_payload`.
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

fn process_window_output(
    mut body: Vec<u8>,
    raw_range: std::ops::Range<usize>,
    id: &str,
    session: &str,
    reference: bool,
    defer: bool,
    current: impl Fn() -> bool + Copy,
) -> Result<(Bytes, bool), Response> {
    use crate::sessions::media_stream;
    let mut refs_valid = true;
    let (raw_range, patches) = {
        let Ok(raw_str) = std::str::from_utf8(&body[raw_range.clone()]) else {
            return Err(blocked("unavailable"));
        };
        let mut envelope_map = serde_json::Map::new();
        let mut messages_raw: Option<&str> = None;
        let mut envelope_ok = true;
        if media_stream::for_each_json_object_field_while(raw_str, current, |k, v| {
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
        })
        .is_none()
            || !envelope_ok
        {
            return Err(blocked("unavailable"));
        }
        if envelope_map.get("status").and_then(Value::as_str) != Some("window") {
            if messages_raw.is_some() {
                envelope_map.insert("messages".into(), Value::Null);
            }
            if !crate::sessions::contracts::valid(
                crate::sessions::contracts::get("window", true),
                &Value::Object(envelope_map),
            ) {
                return Err(blocked("unavailable"));
            }
            (raw_range, Vec::new())
        } else {
            let user_files_marker = envelope_map.remove("userFiles");
            if user_files_marker.as_ref().is_some_and(|v| v.as_str() != Some(user_files::REFERENCE)) {
                return Err(blocked("unavailable"));
            }
            if reference && user_files_marker.is_none() {
                refs_valid = false;
            }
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
            let mut patches: Vec<(usize, usize, String)> = Vec::new();
            if media_stream::try_each_json_array_item(messages_str, 201, current, |index, msg_str| {
                if index >= 200 {
                    return false;
                }
                let (mut id_tok, mut type_tok, mut time_tok, mut files_tok) = (None, None, None, None);
                if media_stream::for_each_json_object_field_while(msg_str, current, |k, v| match k {
                    "id" => id_tok = Some(v),
                    "type" => type_tok = Some(v),
                    "time" => time_tok = Some(v),
                    "files" => files_tok = Some(v),
                    _ => {}
                })
                .is_none()
                {
                    return false;
                }
                let (Some(id_tok), Some(type_tok), Some(time_tok)) = (id_tok, type_tok, time_tok) else {
                    return false;
                };
                if id_tok.len() > 2048 || type_tok.len() > 128 {
                    return false;
                }
                let Some(id_str) = decode_short_json_str(id_tok) else {
                    return false;
                };
                let id_utf16 = if id_str.is_ascii() { id_str.len() } else { id_str.encode_utf16().count() };
                if !(1..=256).contains(&id_utf16) {
                    return false;
                }
                let Some(type_str) = decode_short_json_str(type_tok) else {
                    return false;
                };
                if !valid_window_message_type(type_str.as_ref()) {
                    return false;
                }
                let mut created_tok = None;
                if media_stream::for_each_json_object_field_while(time_tok, current, |k, v| {
                    if k == "created" {
                        created_tok = Some(v);
                    }
                })
                .is_none()
                {
                    return false;
                }
                let Some(created_tok) = created_tok.filter(|t| t.len() <= 64) else {
                    return false;
                };
                if serde_json::from_str::<serde_json::Number>(created_tok).is_err() {
                    return false;
                }
                if reference
                    && type_str.as_ref() == "user"
                    && let Some(files_tok) = files_tok
                    && !media_stream::valid_reference_files(files_tok, user_files::FILE_COUNT)
                {
                    // Defer rejecting invalid reference-v1 files until after `placement.current`
                    // (matching TS `session-navigation.ts:86-91` so `blocked/conflict` takes priority).
                    refs_valid = false;
                }
                if can_defer && type_str.as_ref() == "assistant" && msg_str.len() <= media::MESSAGE_LIMIT {
                    let msg_offset = msg_str.as_ptr() as usize - raw_base;
                    if let Some(item_patches) = media_stream::collect_item_patches(&ws_enc, &ses_enc, msg_str) {
                        for (start, end, replacement) in item_patches {
                            patches.push((msg_offset + start, msg_offset + end, replacement));
                        }
                    }
                }
                current()
            })
            .is_none()
            {
                return Err(blocked("unavailable"));
            }
            // Individual message items were already validated above against the pinned
            // `window-output.json` item rules; validate the outer envelope via the pinned schema.
            envelope_map.insert("messages".into(), Value::Array(Vec::new()));
            if !crate::sessions::contracts::valid(
                crate::sessions::contracts::get("window", true),
                &Value::Object(envelope_map),
            ) {
                return Err(blocked("unavailable"));
            }
            (raw_range, patches)
        }
    };
    if !patches.is_empty() {
        if !current() {
            return Err(blocked("unavailable"));
        }
        let mut patches = patches;
        patches.sort_unstable_by_key(|(start, _, _)| *start);
        // Splice all deferred image URIs in-place inside `body` with ZERO second buffer
        // allocation: every deferred URI (`<= 4096` bytes) is strictly shorter than the `> 32 KiB`
        // data URI it replaces.
        let base = raw_range.start;
        let raw_end = raw_range.end;
        let mut read_pos = base;
        let mut write_pos = 0usize;
        for (rel_start, rel_end, replacement) in patches {
            let start = base + rel_start;
            let end = base + rel_end;
            let rep = replacement.as_bytes();
            if start < read_pos || end > raw_end || rep.len() > end - start {
                return Err(blocked("unavailable"));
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
        write_pos += tail_len;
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

fn valid_outline_payload(method: &str, raw: &str, current: impl Fn() -> bool + Copy) -> bool {
    const MAX_SAFE_INT: f64 = 9_007_199_254_740_991.0;
    fn present_non_null<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
    where
        D: serde::Deserializer<'de>,
        T: serde::Deserialize<'de>,
    {
        T::deserialize(d).map(Some)
    }
    fn present_nullable<'de, D, T>(d: D) -> Result<Option<Option<T>>, D::Error>
    where
        D: serde::Deserializer<'de>,
        T: serde::Deserialize<'de>,
    {
        <Option<T> as serde::Deserialize<'de>>::deserialize(d).map(Some)
    }
    fn all_rows<'a, T: serde::Deserialize<'a>>(
        raw: &'a RawValue,
        max: usize,
        current: impl Fn() -> bool,
        mut valid: impl FnMut(T) -> bool,
    ) -> bool {
        crate::sessions::media_stream::try_each_json_array_item(raw.get(), max + 1, current, |i, item| {
            i < max && serde_json::from_str::<T>(item).is_ok_and(&mut valid)
        })
        .is_some()
    }
    struct JsonNum(f64);
    impl<'de> serde::Deserialize<'de> for JsonNum {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = JsonNum;
                fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                    f.write_str("a JSON number")
                }
                fn visit_i64<E>(self, v: i64) -> Result<Self::Value, E> {
                    Ok(JsonNum(v as f64))
                }
                fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
                    Ok(JsonNum(v as f64))
                }
                fn visit_f64<E>(self, v: f64) -> Result<Self::Value, E> {
                    Ok(JsonNum(v))
                }
            }
            d.deserialize_any(V)
        }
    }
    let valid_int = |n: &JsonNum, min: f64| n.0.is_finite() && n.0.fract() == 0.0 && n.0 >= min && n.0 <= MAX_SAFE_INT;
    let valid_blocked_reason = |r: &str| {
        matches!(r, "unavailable" | "maintenance_required" | "conflict" | "not_deletable" | "unsupported_storage")
    };
    let utf16_len = |s: &str| s.encode_utf16().count();

    if method == "outlinePreview" {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct PreviewEntry {
            id: String,
            text: String,
            tools: String,
        }
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct PreviewDoc<'a> {
            status: String,
            #[serde(default, deserialize_with = "present_non_null")]
            reason: Option<String>,
            #[serde(borrow, default, deserialize_with = "present_non_null")]
            entries: Option<&'a RawValue>,
        }
        let Ok(doc) = serde_json::from_str::<PreviewDoc>(raw) else { return false };
        return match doc.status.as_str() {
            "blocked" => doc.entries.is_none() && doc.reason.as_deref().is_some_and(valid_blocked_reason),
            "previews" => {
                doc.reason.is_none()
                    && doc.entries.as_ref().is_some_and(|entries| {
                        all_rows(entries, 12, current, |e: PreviewEntry| {
                            let id_len = utf16_len(&e.id);
                            (1..=256).contains(&id_len) && utf16_len(&e.text) <= 4096 && utf16_len(&e.tools) <= 4096
                        })
                    })
            }
            _ => false,
        };
    }

    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Omitted {
        reasoning: JsonNum,
        text: JsonNum,
        #[serde(rename = "continues")]
        _continues: bool,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Entry<'a> {
        id: String,
        seq: JsonNum,
        #[serde(rename = "type")]
        kind: String,
        tools: JsonNum,
        reasoning: JsonNum,
        #[serde(default, deserialize_with = "present_non_null")]
        text: Option<JsonNum>,
        #[serde(default, deserialize_with = "present_non_null")]
        #[serde(rename = "toolName")]
        tool_name: Option<String>,
        #[serde(rename = "toolNames", borrow, default, deserialize_with = "present_non_null")]
        tool_names: Option<&'a RawValue>,
        #[serde(default, deserialize_with = "present_non_null")]
        layout: Option<String>,
        #[serde(default, deserialize_with = "present_non_null")]
        omitted: Option<Omitted>,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Cursor {
        after: JsonNum,
        through: JsonNum,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Checkpoint {
        after: JsonNum,
        through: JsonNum,
        digest: String,
        #[serde(rename = "changed")]
        _changed: bool,
    }
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct OutlineDoc<'a> {
        status: String,
        #[serde(default, deserialize_with = "present_non_null")]
        reason: Option<String>,
        #[serde(borrow, default, deserialize_with = "present_non_null")]
        entries: Option<&'a RawValue>,
        #[serde(default, deserialize_with = "present_non_null")]
        total: Option<JsonNum>,
        #[serde(default, deserialize_with = "present_nullable")]
        cursor: Option<Option<Cursor>>,
        #[serde(borrow, default, deserialize_with = "present_non_null")]
        checkpoints: Option<&'a RawValue>,
    }
    let Ok(doc) = serde_json::from_str::<OutlineDoc>(raw) else { return false };
    match doc.status.as_str() {
        "blocked" => {
            doc.entries.is_none()
                && doc.total.is_none()
                && doc.cursor.is_none()
                && doc.checkpoints.is_none()
                && doc.reason.as_deref().is_some_and(valid_blocked_reason)
        }
        "outline" => {
            if doc.reason.is_some() {
                return false;
            }
            let (Some(entries), Some(total), Some(cursor), Some(checkpoints)) =
                (&doc.entries, &doc.total, &doc.cursor, &doc.checkpoints)
            else {
                return false;
            };
            if !valid_int(total, 0.0) {
                return false;
            }
            if let Some(c) = cursor
                && (!valid_int(&c.after, 0.0) || !valid_int(&c.through, 0.0))
            {
                return false;
            }
            let valid_layout = |s: &str| {
                let markers =
                    |p: &str, max: usize| p.len() <= max && p.bytes().all(|b| matches!(b, b'R' | b'T' | b'X'));
                s.split_once('-').map_or_else(|| markers(s, 1000), |(a, b)| markers(a, 500) && markers(b, 500))
            };
            let valid_tools = |e: &Entry<'_>| {
                if method != super::OUTLINE_TOOLS || e.tools.0 <= 1.0 {
                    return e.tool_names.is_none();
                }
                let (Some(names), Some(layout)) = (e.tool_names, e.layout.as_deref()) else { return false };
                let visible = layout.bytes().filter(|&b| b == b'X').count();
                if e.kind != "assistant"
                    || visible as f64 > e.tools.0
                    || (e.omitted.is_none() && visible as f64 != e.tools.0)
                {
                    return false;
                }
                let mut count = 0;
                all_rows(names, visible, current, |name: String| {
                    count += 1;
                    utf16_len(&name) <= 256
                }) && count == visible
            };
            all_rows(entries, 16_384, current, |e: Entry<'_>| {
                let id_len = utf16_len(&e.id);
                (1..=256).contains(&id_len)
                    && valid_int(&e.seq, 0.0)
                    && matches!(
                        e.kind.as_str(),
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
                    && valid_int(&e.tools, 0.0)
                    && valid_int(&e.reasoning, 0.0)
                    && e.text.as_ref().is_none_or(|t| valid_int(t, 0.0))
                    && e.tool_name.as_deref().is_none_or(|n| utf16_len(n) <= 256)
                    && e.layout.as_deref().is_none_or(valid_layout)
                    && e.omitted.as_ref().is_none_or(|o| valid_int(&o.reasoning, 0.0) && valid_int(&o.text, 0.0))
                    && (e.omitted.is_some() == e.layout.as_deref().is_some_and(|l| l.contains('-')))
                    && valid_tools(&e)
            }) && all_rows(checkpoints, 512, current, |c: Checkpoint| {
                valid_int(&c.after, -1.0)
                    && valid_int(&c.through, 0.0)
                    && c.digest.len() == 64
                    && c.digest.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
            })
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)] // The fields are the checked HTTP scope, projection options and cancellation.
pub(super) fn process_history_payload(
    status: Status,
    mut body: Vec<u8>,
    method: &str,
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
    if matches!(method, "window" | "windowUserFilesV1" | "windowFilteredV1") {
        return process_window_payload(status, body, id, session, reference, defer, current);
    }
    let body: Bytes = body.into();
    let Some(envelope) = parse_envelope(&body, current) else { return Err(blocked("unavailable")) };
    let Some(raw_str) = envelope.output else { return Err(blocked("unavailable")) };
    let raw_bytes = raw_str.as_bytes();
    let offset = raw_bytes.as_ptr() as usize - body.as_ptr() as usize;
    let raw_range = offset..offset + raw_bytes.len();
    // `outline` / `outlinePreview` deserialize directly into flat `#[serde(deny_unknown_fields)]`
    // structs (zero `BTreeMap`s) after O(1)-memory node and per-string length checks, keeping peak
    // RAM well below the 56 MiB History pool reservation even for adversarial 24 MiB payloads.
    const MAX_OUTLINE_NODES: usize = 400_000;
    const MAX_OUTLINE_STRING_BYTES: usize = 64 * 1024;
    if !status.is_success()
        || raw_bytes.len() > 24 * 1024 * 1024
        || !crate::sessions::media_stream::json_bounds_within_while(
            raw_bytes,
            MAX_OUTLINE_NODES,
            MAX_OUTLINE_STRING_BYTES,
            current,
        )
        || !current()
        || !valid_outline_payload(method, raw_str, current)
        || !current()
    {
        return Err(blocked("unavailable"));
    }
    Ok((detach_or_slice(body, raw_range), true))
}

#[test]
fn outline_tools_validate_names_only_for_the_negotiated_method() {
    let accepts = |method: &str, entry: &Value| {
        let output = json!({"status":"outline","entries":[entry],"total":1,"cursor":null,"checkpoints":[]});
        let body = serde_json::to_vec(&json!({"output":output})).unwrap();
        process_history_payload(Status::OK, body, method, "w", "s", false, false, || true)
            .is_ok_and(|(bytes, _)| serde_json::from_slice::<Value>(&bytes).unwrap() == output)
    };
    let method = "outlineLayoutToolsV1";
    let mut entry = json!({"id":"m","seq":0,"type":"assistant","tools":2,"reasoning":1,
        "toolName":"read","layout":"XXR","toolNames":["read","grep"]});
    assert!(accepts(method, &entry));
    assert!(!accepts("outlineLayout", &entry));
    assert!(!accepts("outline", &entry));
    entry["tools"] = json!(3);
    assert!(!accepts(method, &entry));
    entry["layout"] = json!("X-X");
    entry["omitted"] = json!({"text":0,"reasoning":1,"continues":false});
    entry["toolNames"] = json!(["", "🧪".repeat(128)]);
    assert!(accepts(method, &entry));
    for bad in [
        json!(null),
        json!(["read"]),
        json!(["read", null]),
        json!(["read", "edit", "grep"]),
        json!(["read", "🧪".repeat(129)]),
    ] {
        entry["toolNames"] = bad;
        assert!(!accepts(method, &entry));
    }
    entry.as_object_mut().unwrap().remove("toolNames");
    assert!(!accepts(method, &entry));
    assert!(accepts("outlineLayout", &entry));
    entry["tools"] = json!(1);
    entry["layout"] = json!("X-R");
    assert!(accepts(method, &entry));
}

#[test]
fn outline_tools_keep_the_page_node_bound_even_with_short_names() {
    let entry = json!({"id":"m","seq":0,"type":"assistant","tools":1000,"reasoning":0,
        "layout":"X".repeat(1000),"toolNames":vec![""; 1000]})
    .to_string();
    let accepts = |count: usize| {
        let rows = vec![entry.as_str(); count].join(",");
        let body = format!(
            r#"{{"output":{{"status":"outline","entries":[{rows}],"total":{count},"cursor":null,"checkpoints":[]}}}}"#
        );
        process_history_payload(Status::OK, body.into_bytes(), "outlineLayoutToolsV1", "w", "s", false, false, || true)
            .is_ok()
    };
    assert!(accepts(1));
    assert!(!accepts(400));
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
        let body = serde_json::to_vec(&json!({ "output": output })).unwrap();
        process_history_payload(Status::OK, body, "window", "w", "s", false, false, || true)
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
        "output": {
            "status": "invalid",
            "messages": [],
            "older": null,
            "newer": null,
            "resume": { "kind": "latest" },
            "latest": true
        }
    }))
    .unwrap();
    assert!(process_history_payload(Status::OK, bad_envelope, "window", "w", "s", false, false, || true).is_err());
}
