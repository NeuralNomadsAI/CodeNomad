//! The native tool event transitions used before the authoritative page settles.
use super::{Part, Tool, resident_json};
use crate::Message;
use serde_json::Value;
use std::{mem::size_of, sync::Arc};

const LIVE_BYTES: usize = 256 * 1024;

fn no_progress(metadata: &Value) -> bool {
    metadata.is_null() || metadata.as_object().is_some_and(|fields| fields.is_empty())
}

fn execute_calls(metadata: &Value) -> &[Value] {
    metadata["toolCalls"].as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn merge(live: &Arc<Tool>, fetched: &mut Arc<Tool>) {
    let replace = match (live.status.as_str(), fetched.status.as_str()) {
        ("streaming", "streaming") => live
            .input
            .as_str()
            .zip(fetched.input.as_str())
            .is_some_and(|(live, fetched)| live.len() > fetched.len() && live.starts_with(fetched)),
        ("running", "streaming") => true,
        ("completed" | "error", "streaming" | "running") => true,
        ("running", "running")
            if no_progress(&fetched.metadata) && !no_progress(&live.metadata) =>
        {
            // Native history can retain the initial {} after SSE-only progress.
            let snapshot = Arc::make_mut(fetched);
            snapshot.metadata = live.metadata.clone();
            measure(snapshot);
            false
        }
        ("running", "running") if live.name == "execute" && fetched.name == "execute" => {
            let saved = execute_calls(&live.metadata);
            let published = execute_calls(&fetched.metadata);
            if saved.len() >= published.len()
                && saved
                    .iter()
                    .zip(published)
                    .all(|(a, b)| a["tool"] == b["tool"])
            {
                let calls = published
                    .iter()
                    .zip(saved)
                    .map(|(http, sse)| {
                        if http["status"] == "running" && sse["status"] != "running" {
                            let mut merged = sse.clone();
                            if let (Some(dst), Some(src)) =
                                (merged.as_object_mut(), http.as_object())
                                && !dst.contains_key("input")
                                && let Some(input) = src.get("input")
                            {
                                dst.insert("input".into(), input.clone());
                            }
                            merged
                        } else {
                            http.clone()
                        }
                    })
                    .chain(saved.iter().skip(published.len()).cloned())
                    .collect();
                let snapshot = Arc::make_mut(fetched);
                if let Some(fields) = snapshot.metadata.as_object_mut() {
                    fields.insert("toolCalls".into(), Value::Array(calls));
                }
                measure(snapshot);
            }
            false
        }
        _ => false,
    };
    if replace {
        let index = fetched.part_index;
        let fetched_tool_ordinal = fetched.tool_ordinal;
        let fetched_started = fetched.started;
        let fetched_message_created = fetched.message_created;
        *fetched = live.clone();
        let merged = Arc::make_mut(fetched);
        merged.part_index = index;
        if merged.tool_ordinal.is_none() {
            merged.tool_ordinal = fetched_tool_ordinal;
        }
        if merged.started.is_none() {
            merged.started = fetched_started;
        }
        if merged.message_created.is_none() {
            merged.message_created = fetched_message_created;
        }
    } else if matches!(fetched.status.as_str(), "streaming" | "running") {
        if live.status == "running" && fetched.started.is_none() && live.started.is_some() {
            Arc::make_mut(fetched).started = live.started;
        }
        if fetched.ended.is_none() && live.ended.is_some() {
            Arc::make_mut(fetched).ended = live.ended;
        }
    }
}

pub(crate) enum Fit {
    Applied(Arc<Tool>),
    Settled(Arc<Tool>),
    Drop,
    Repair,
}

#[cfg(test)]
fn apply(row: &mut Message, kind: &str, data: &Value) -> Fit {
    apply_at(row, kind, data, None)
}

fn extract_inline_text(items: &[Value], needs_backfill: &mut bool) -> Option<String> {
    let mut out = String::new();
    let mut fits = true;
    let mut text_count = 0usize;
    for item in items {
        if item["type"] != "text" {
            *needs_backfill = true;
            continue;
        }
        let Some(text) = item["text"].as_str() else {
            *needs_backfill = true;
            continue;
        };
        if !fits {
            continue;
        }
        let sep = usize::from(text_count > 0);
        let add = text.len().saturating_add(sep);
        if out.len().saturating_add(add) > LIVE_BYTES {
            fits = false;
            *needs_backfill = true;
            continue;
        }
        if sep > 0 {
            out.push('\n');
        }
        out.push_str(text);
        text_count += 1;
    }
    fits.then_some(out)
}

fn check_and_commit_tool_totals(
    totals: Option<&mut crate::history::RowTotals>,
    prior: &Tool,
    next: &Tool,
) -> bool {
    let Some(t) = totals else {
        return true;
    };
    let candidate = crate::history::RowTotals {
        resident: t
            .resident
            .saturating_sub(prior.bytes)
            .saturating_add(next.bytes),
        reasoning: t.reasoning,
        attachments: t.attachments,
        media: t
            .media
            .saturating_sub(prior.media_bytes())
            .saturating_add(next.media_bytes()),
        tool_text: t
            .tool_text
            .saturating_sub(prior.output_bytes)
            .saturating_add(next.output_bytes),
    };
    if candidate.within_limits().is_err() {
        return false;
    }
    *t = candidate;
    true
}

pub(crate) fn apply_at(row: &mut Message, kind: &str, data: &Value, at: Option<u64>) -> Fit {
    apply_inner(row, None, kind, data, at).0
}

pub(crate) fn apply_at_checked(
    row: &mut Message,
    totals: &mut crate::history::RowTotals,
    kind: &str,
    data: &Value,
    at: Option<u64>,
) -> (Fit, bool) {
    apply_inner(row, Some(totals), kind, data, at)
}

fn apply_inner(
    row: &mut Message,
    totals: Option<&mut crate::history::RowTotals>,
    kind: &str,
    data: &Value,
    at: Option<u64>,
) -> (Fit, bool) {
    // Durable tool checkpoints carry opaque restart state for Code Mode, not transcript UI changes.
    if kind == "session.tool.durable" {
        return (Fit::Drop, true);
    }
    let at = at.filter(|at| *at > 0);
    let Some(id) = data["id"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 256)
    else {
        return (Fit::Repair, true);
    };
    let terminal = matches!(kind, "session.tool.success" | "session.tool.failed");
    if row.role != "assistant" || (row.completed && !terminal) {
        return (Fit::Drop, true);
    }
    let prior_idx = row
        .parts
        .iter()
        .position(|part| matches!(part, Part::Tool(tool) if tool.id == id));
    if kind == "session.tool.input.started" {
        if prior_idx.is_some() {
            return (Fit::Drop, true);
        }
        let Some(name) = data["name"].as_str().filter(|name| name.len() <= 256) else {
            return (Fit::Repair, true);
        };
        if row.parts.len() >= 1000 {
            return (Fit::Repair, true);
        }
        let mut tool = Tool {
            part_index: None,
            tool_ordinal: None,
            id: id.into(),
            name: name.into(),
            status: "streaming".into(),
            input: Value::String(String::new()),
            metadata: Value::Null,
            output: String::new(),
            error: String::new(),
            started: at,
            message_created: None,
            ended: None,
            pictures: Vec::new(),
            bytes: 0,
            output_bytes: 0,
        };
        measure(&mut tool);
        if let Some(t) = totals {
            let added = size_of::<Part>().saturating_add(tool.bytes);
            let next_resident = t.resident.saturating_add(added);
            if next_resident > crate::history::MAX_BYTES {
                return (Fit::Applied(Arc::new(tool)), false);
            }
            t.resident = next_resident;
        }
        let tool = Arc::new(tool);
        row.parts.push(Part::Tool(tool.clone()));
        return (Fit::Applied(tool), true);
    }
    let Some(prior_idx) = prior_idx else {
        return (Fit::Repair, true);
    };
    let Part::Tool(prior) = &mut row.parts[prior_idx] else {
        unreachable!()
    };
    match kind {
        "session.tool.input.delta" | "session.tool.input.ended" => {
            if prior.status != "streaming" {
                return (Fit::Drop, true);
            }
            let append = kind.ends_with(".delta");
            let Some(next) = data[if append { "delta" } else { "text" }].as_str() else {
                return (Fit::Repair, true);
            };
            let Value::String(ref old_input) = prior.input else {
                return (Fit::Repair, true);
            };
            let old_len = old_input.len();
            let new_input_len = if append {
                old_len.saturating_add(next.len())
            } else {
                next.len()
            };
            if new_input_len > LIVE_BYTES {
                return (Fit::Repair, true);
            }
            let new_bytes = prior
                .bytes
                .saturating_sub(old_len)
                .saturating_add(new_input_len);
            if new_bytes.saturating_add(prior.output_bytes) > LIVE_BYTES {
                return (Fit::Repair, true);
            }
            if let Some(t) = totals {
                let next_resident = t
                    .resident
                    .saturating_sub(prior.bytes)
                    .saturating_add(new_bytes);
                if next_resident > crate::history::MAX_BYTES {
                    return (Fit::Applied(prior.clone()), false);
                }
                t.resident = next_resident;
            }
            let tool = Arc::make_mut(prior);
            if let Value::String(ref mut input) = tool.input {
                if !append {
                    input.clear();
                }
                input.push_str(next);
            }
            tool.bytes = new_bytes;
            return (Fit::Applied(prior.clone()), true);
        }
        "session.tool.called" => {
            if prior.status != "streaming" || prior.ended.is_some() {
                return (Fit::Drop, true);
            }
            let mut tool = (**prior).clone();
            tool.status = "running".into();
            tool.started = at.or(tool.started);
            tool.input = data["input"].clone();
            tool.metadata = Value::Null;
            measure(&mut tool);
            if tool.bytes.saturating_add(tool.output_bytes) > LIVE_BYTES {
                return (Fit::Repair, true);
            }
            if !check_and_commit_tool_totals(totals, prior, &tool) {
                return (Fit::Applied(Arc::new(tool)), false);
            }
            let tool = Arc::new(tool);
            *prior = tool.clone();
            return (Fit::Applied(tool), true);
        }
        "session.tool.progress" => {
            if prior.ended.is_some() {
                return (Fit::Drop, true);
            }
            if prior.status != "running" {
                return (
                    if prior.status == "streaming" {
                        Fit::Repair
                    } else {
                        Fit::Drop
                    },
                    true,
                );
            }
            let mut tool = (**prior).clone();
            tool.metadata = data["metadata"].clone();
            measure(&mut tool);
            if tool.name == "execute"
                && tool.bytes.saturating_add(tool.output_bytes) > LIVE_BYTES
                && let Some(calls) = tool
                    .metadata
                    .as_object_mut()
                    .and_then(|fields| fields.get_mut("toolCalls"))
                    .and_then(Value::as_array_mut)
            {
                // Drop only the largest nested inputs until the progress payload fits LIVE_BYTES.
                let mut by_size: Vec<(usize, usize)> = calls
                    .iter()
                    .enumerate()
                    .filter_map(|(idx, call)| {
                        let input = call.as_object()?.get("input")?;
                        let (nodes, bytes) = resident_json(input);
                        Some((idx, nodes.saturating_add(bytes)))
                    })
                    .collect();
                by_size.sort_by(|a, b| b.1.cmp(&a.1));
                let mut over = tool
                    .bytes
                    .saturating_add(tool.output_bytes)
                    .saturating_sub(LIVE_BYTES);
                for (idx, size) in by_size {
                    if over == 0 {
                        break;
                    }
                    if let Some(fields) = calls[idx].as_object_mut() {
                        fields.remove("input");
                        over = over.saturating_sub(size);
                    }
                }
                measure(&mut tool);
            }
            if tool.bytes.saturating_add(tool.output_bytes) > LIVE_BYTES {
                return (Fit::Repair, true);
            }
            if !check_and_commit_tool_totals(totals, prior, &tool) {
                return (Fit::Applied(Arc::new(tool)), false);
            }
            let tool = Arc::new(tool);
            *prior = tool.clone();
            return (Fit::Applied(tool), true);
        }
        "session.tool.success" | "session.tool.failed" => {
            if !matches!(prior.status.as_str(), "streaming" | "running") {
                return (Fit::Drop, true);
            }
            let Some(ended) = at.or(prior.ended) else {
                return (Fit::Repair, true);
            };
            let mut needs_backfill =
                prior.status != "running" || row.completed || prior.started.is_none();
            let mut tool = (**prior).clone();
            tool.ended = Some(ended);
            if data.get("truncated").and_then(Value::as_bool) == Some(true)
                || data
                    .get("omitted")
                    .is_some_and(|v| !v.is_null() && v != &Value::Bool(false))
            {
                needs_backfill = true;
            }
            if kind == "session.tool.success" {
                tool.status = "completed".into();
                if data
                    .get("attachments")
                    .and_then(Value::as_array)
                    .is_some_and(|items| !items.is_empty())
                {
                    needs_backfill = true;
                }
                if let Some(items) = data.get("content").and_then(Value::as_array) {
                    if let Some(out) = extract_inline_text(items, &mut needs_backfill) {
                        tool.output = out;
                    }
                    let mut media_budget = LIVE_BYTES;
                    let live_pictures = super::media::tool_content_pictures(
                        items,
                        &row.id,
                        tool.part_index.unwrap_or(0),
                        &mut media_budget,
                    );
                    let mut images = live_pictures
                        .iter()
                        .filter(|picture| picture.is_image())
                        .peekable();
                    let replaces_images = images.peek().is_some()
                        && (images
                            .all(|picture| picture.source != super::PictureSource::Unavailable)
                            || !tool.pictures.iter().any(|picture| {
                                picture.is_image()
                                    && picture.source != super::PictureSource::Unavailable
                            }));
                    let replaces_files = live_pictures.iter().any(|picture| !picture.is_image());
                    tool.pictures.retain(|picture| {
                        if picture.is_image() {
                            !replaces_images
                        } else {
                            !replaces_files
                        }
                    });
                    tool.pictures.extend(
                        live_pictures
                            .into_iter()
                            .filter(|picture| !picture.is_image() || replaces_images),
                    );
                } else {
                    needs_backfill = true;
                }
            } else {
                tool.status = "error".into();
                if data
                    .get("attachments")
                    .and_then(Value::as_array)
                    .is_some_and(|items| !items.is_empty())
                {
                    needs_backfill = true;
                }
                if let Some(content) = data.get("content").filter(|v| !v.is_null()) {
                    if let Some(items) = content.as_array() {
                        if let Some(out) = extract_inline_text(items, &mut needs_backfill) {
                            tool.output = out;
                        }
                    } else {
                        needs_backfill = true;
                    }
                }
                match data["error"]["message"]
                    .as_str()
                    .or_else(|| data["error"].as_str())
                {
                    Some(msg) if msg.len() <= LIVE_BYTES => {
                        tool.error = msg.into();
                    }
                    _ => {
                        needs_backfill = true;
                    }
                }
            }
            if let Some(meta) = data.get("metadata").filter(|m| !m.is_null()) {
                let (nodes, bytes) = resident_json(meta);
                if nodes.saturating_add(bytes) <= LIVE_BYTES {
                    tool.metadata = meta.clone();
                } else {
                    needs_backfill = true;
                }
            } else if !no_progress(&tool.metadata) {
                needs_backfill = true;
            }
            measure(&mut tool);
            if tool
                .bytes
                .saturating_add(tool.output_bytes)
                .saturating_add(tool.media_bytes())
                > LIVE_BYTES
            {
                // Keep settled status and frozen timer even when payload awaits HTTP.
                needs_backfill = true;
                tool.output.clear();
                tool.error.clear();
                tool.metadata = Value::Null;
                tool.pictures.clear();
                measure(&mut tool);
            }
            if !check_and_commit_tool_totals(totals, prior, &tool) {
                let tool = Arc::new(tool);
                let fit = if needs_backfill {
                    Fit::Settled(tool)
                } else {
                    Fit::Applied(tool)
                };
                return (fit, false);
            }
            let tool = Arc::new(tool);
            *prior = tool.clone();
            return (
                if needs_backfill {
                    Fit::Settled(tool)
                } else {
                    Fit::Applied(tool)
                },
                true,
            );
        }
        _ => return (Fit::Repair, true),
    }
}

fn measure(tool: &mut Tool) {
    let (input_nodes, input_text) = resident_json(&tool.input);
    let (metadata_nodes, metadata_text) = resident_json(&tool.metadata);
    tool.bytes = size_of::<Tool>()
        + tool.id.len()
        + tool.name.len()
        + tool.status.len()
        + input_nodes
        + input_text
        + metadata_nodes;
    tool.output_bytes = metadata_text + tool.output.len() + tool.error.len();
}

pub fn install(row: &mut Message, tool: Arc<Tool>) {
    if let Some(current) = row.parts.iter_mut().find_map(|part| match part {
        Part::Tool(current) if current.id == tool.id => Some(current),
        _ => None,
    }) {
        *current = tool;
    } else {
        row.parts.push(Part::Tool(tool));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn large_execute_progress_keeps_statuses_and_pages_recover_missing_calls() {
        let row = |metadata| {
            crate::history::decode_message(&json!({
            "id":"row","type":"assistant","content":[
                {"type":"tool","id":"call","name":"execute","state":{"status":"running","input":{},"metadata":metadata}}
            ]
        })).unwrap()
        };
        let mut live = row(json!({}));
        let calls: Vec<_> = (0..4)
            .map(|index| {
                json!({
                    "tool":"write","status":if index == 3 {"running"} else {"completed"},
                    "input":{"filePath":format!("{index}.txt"),"content":"x".repeat(70 * 1024)}
                })
            })
            .collect();
        let Fit::Applied(tool) = apply(
            &mut live,
            "session.tool.progress",
            &json!({"id":"call","metadata":{"toolCalls":calls}}),
        ) else {
            panic!("large progress snapshot was lost")
        };
        assert_eq!(execute_calls(&tool.metadata).len(), 4);
        assert_eq!(tool.metadata["toolCalls"][3]["status"], "running");
        assert!(
            execute_calls(&tool.metadata)
                .iter()
                .all(|call| call["tool"] == "write")
        );
        assert!(
            execute_calls(&tool.metadata)
                .iter()
                .any(|call| call.get("input").is_none())
        );
        assert!(
            execute_calls(&tool.metadata)
                .iter()
                .any(|call| call.get("input").is_some())
        );
        assert!(tool.bytes + tool.output_bytes <= LIVE_BYTES);

        // Mixed sizes: only oversized inputs are dropped, keeping smaller call titles intact.
        let mut mixed = row(json!({}));
        let Fit::Applied(trimmed) = apply(
            &mut mixed,
            "session.tool.progress",
            &json!({"id":"call","metadata":{"toolCalls":[
                {"tool":"read","status":"completed","input":{"filePath":"small.rs"}},
                {"tool":"write","status":"running","input":{"filePath":"big.txt","content":"x".repeat(LIVE_BYTES)}}
            ]}}),
        ) else {
            panic!("mixed progress snapshot was lost")
        };
        assert_eq!(
            trimmed.metadata["toolCalls"][0]["input"]["filePath"],
            "small.rs"
        );
        assert!(trimmed.metadata["toolCalls"][1].get("input").is_none());
        assert!(trimmed.bytes + trimmed.output_bytes <= LIVE_BYTES);

        let mut behind = [Arc::new(row(
            json!({"title":"HTTP title","toolCalls":calls[..1]}),
        ))];
        crate::content::merge_page(&[Arc::new(live.clone())], &mut behind).unwrap();
        let Part::Tool(restored) = &behind[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(execute_calls(&restored.metadata).len(), 4);
        assert_eq!(restored.metadata["title"], "HTTP title");
        assert_eq!(
            restored.metadata["toolCalls"][0]["input"]["content"]
                .as_str()
                .unwrap()
                .len(),
            70 * 1024
        );

        let older = row(json!({"toolCalls":calls[..1]}));
        let mut ahead = [Arc::new(row(json!({"toolCalls":calls})))];
        crate::content::merge_page(&[Arc::new(older)], &mut ahead).unwrap();
        let Part::Tool(restored) = &ahead[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(execute_calls(&restored.metadata).len(), 4);
    }

    #[test]
    fn input_appends_but_progress_replaces() {
        let mut row =
            crate::history::decode_message(&json!({"id":"row","type":"assistant"})).unwrap();
        let events = [
            ("input.started", json!({"id":"call","name":"bash"})),
            ("input.delta", json!({"id":"call","delta":"{\"command\":"})),
            ("input.delta", json!({"id":"call","delta":"\"sample\"}"})),
        ];
        for (kind, data) in events {
            assert!(matches!(
                apply(&mut row, &format!("session.tool.{kind}"), &data),
                Fit::Applied(_)
            ));
        }
        let Part::Tool(tool) = &row.parts[0] else {
            panic!("tool part")
        };
        assert_eq!(tool.input, "{\"command\":\"sample\"}");
        for (kind, data) in [
            ("called", json!({"id":"call","input":{"command":"sample"}})),
            (
                "progress",
                json!({"id":"call","metadata":{"output":"first","title":"old"}}),
            ),
            (
                "progress",
                json!({"id":"call","metadata":{"output":"second"}}),
            ),
        ] {
            assert!(matches!(
                apply(&mut row, &format!("session.tool.{kind}"), &data),
                Fit::Applied(_)
            ));
        }
        let Part::Tool(tool) = &row.parts[0] else {
            panic!("tool part")
        };
        assert_eq!(tool.metadata, json!({"output":"second"}));
        assert!(matches!(
            apply(
                &mut row,
                "session.tool.input.delta",
                &json!({"id":"call","delta":"stale"})
            ),
            Fit::Drop
        ));
        assert!(matches!(
            apply(
                &mut row,
                "session.tool.progress",
                &json!({"id":"missing","metadata":{}})
            ),
            Fit::Repair
        ));
    }

    #[test]
    fn running_http_page_without_timestamp_preserves_live_start() {
        let mut live =
            crate::history::decode_message(&json!({"id":"row","type":"assistant"})).unwrap();
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.input.started",
                &json!({"id":"call","name":"bash"}),
                Some(1_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.called",
                &json!({"id":"call","input":{"command":"sleep 5"}}),
                Some(2_000)
            ),
            Fit::Applied(_)
        ));
        let mut fetched = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"row","type":"assistant","content":[
                    {"type":"tool","id":"call","name":"bash","state":{"status":"running","input":{"command":"sleep 5"}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(live)], &mut fetched).unwrap();
        let Part::Tool(tool) = &fetched[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(tool.started, Some(2_000));
    }

    #[test]
    fn tool_success_and_failed_settle_immediately_with_end_timestamp() {
        let mut live =
            crate::history::decode_message(&json!({"id":"row","type":"assistant"})).unwrap();
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.input.started",
                &json!({"id":"a","name":"bash"}),
                Some(1_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.called",
                &json!({"id":"a","input":{"command":"echo hi"}}),
                Some(2_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.progress",
                &json!({"id":"a","metadata":{"output":"hi"}}),
                Some(2_500)
            ),
            Fit::Applied(_)
        ));
        let Fit::Settled(done) = apply_at(
            &mut live,
            "session.tool.success",
            &json!({"id":"a","content":[
                {"type":"text","text":"hi"},
                {"type":"file","name":"report.pdf","mime":"application/pdf","uri":"file:///report.pdf"},
                {"type":"file","name":"ready.png","mime":"image/png","uri":"https://example.test/ready.png"},
                {"type":"file","name":"absent.png","mime":"image/png","uri":"file:///absent.png"}
            ]}),
            Some(5_000),
        ) else {
            panic!("expected Settled")
        };
        assert_eq!(done.status, "completed");
        assert_eq!(done.started, Some(2_000));
        assert_eq!(done.ended, Some(5_000));
        assert_eq!(done.output, "hi");
        assert_eq!(done.metadata["output"], "hi");
        assert_eq!(done.pictures.len(), 3);
        assert!(!done.pictures[0].is_image());
        assert!(matches!(
            done.pictures[1].source,
            super::super::PictureSource::Http(_)
        ));

        // A stale running HTTP page must not revert a settled SSE tool or restart its timer.
        let mut stale = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"row","type":"assistant","content":[
                    {"type":"tool","id":"a","name":"bash","time":{"ran":2000},"state":{"status":"running","input":{"command":"echo hi"}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(live.clone())], &mut stale).unwrap();
        let Part::Tool(merged) = &stale[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged.status, "completed");
        assert_eq!(merged.ended, Some(5_000));
        assert_eq!(merged.output, "hi");

        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.input.started",
                &json!({"id":"b","name":"bash"}),
                Some(6_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.called",
                &json!({"id":"b","input":{"command":"false"}}),
                Some(6_500)
            ),
            Fit::Applied(_)
        ));
        let Fit::Applied(failed) = apply_at(
            &mut live,
            "session.tool.failed",
            &json!({"id":"b","error":{"message":"exit 1"}}),
            Some(8_000),
        ) else {
            panic!("expected Applied for complete inline failed tool")
        };
        assert_eq!(failed.status, "error");
        assert_eq!(failed.error, "exit 1");
        assert_eq!(failed.ended, Some(8_000));

        // Even if `called` was missed and live stayed `streaming`, a running HTTP page inherits `ended`.
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.input.started",
                &json!({"id":"c","name":"bash"}),
                Some(9_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.success",
                &json!({"id":"c"}),
                Some(11_000)
            ),
            Fit::Settled(_)
        ));
        let mut running_c = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"row","type":"assistant","content":[
                    {"type":"tool","id":"c","name":"bash","time":{"ran":9500},"state":{"status":"running","input":{"command":"true"}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(live)], &mut running_c).unwrap();
        let merged_c = running_c[0]
            .parts
            .iter()
            .find_map(|part| match part {
                Part::Tool(tool) if tool.id == "c" => Some(tool),
                _ => None,
            })
            .expect("merged tool c");
        assert_eq!(merged_c.ended, Some(11_000));

        // A terminal SSE event still settles a running tool on a completed assistant row.
        let mut done_row = crate::history::decode_message(&json!({
            "id":"done","type":"assistant","time":{"completed":12_000},"content":[
                {"type":"tool","id":"late","name":"bash","time":{"ran":10_000},"state":{"status":"running","input":{"command":"sleep 1"}}}
            ]
        }))
        .unwrap();
        let Fit::Settled(late) = apply_at(
            &mut done_row,
            "session.tool.success",
            &json!({"id":"late"}),
            Some(13_000),
        ) else {
            panic!("expected Settled on completed row")
        };
        assert_eq!(late.ended, Some(13_000));

        // Late called, progress or duplicate terminal events after settlement are dropped.
        assert!(matches!(
            apply_at(
                &mut done_row,
                "session.tool.progress",
                &json!({"id":"late","metadata":{"output":"overwrite"}}),
                Some(14_000)
            ),
            Fit::Drop
        ));
        assert!(matches!(
            apply_at(
                &mut done_row,
                "session.tool.failed",
                &json!({"id":"late"}),
                Some(15_000)
            ),
            Fit::Drop
        ));
        // Completed HTTP page that still reports the tool running preserves SSE ended.
        let mut stale_done = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"done","type":"assistant","time":{"completed":12_000},"content":[
                    {"type":"tool","id":"late","name":"bash","time":{"ran":10_000},"state":{"status":"running","input":{"command":"sleep 1"}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(done_row)], &mut stale_done).unwrap();
        let Part::Tool(merged_late) = &stale_done[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged_late.ended, Some(13_000));

        // Oversized non-object execute metadata returns Repair without panicking, and equal-length
        // execute toolCalls preserve HTTP inputs while adopting settled SSE statuses.
        let mut exec_row =
            crate::history::decode_message(&json!({"id":"ex","type":"assistant"})).unwrap();
        assert!(matches!(
            apply_at(
                &mut exec_row,
                "session.tool.input.started",
                &json!({"id":"e1","name":"execute"}),
                Some(1_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut exec_row,
                "session.tool.called",
                &json!({"id":"e1","input":{"code":"1"}}),
                Some(1_500)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut exec_row,
                "session.tool.progress",
                &json!({"id":"e1","metadata":"x".repeat(LIVE_BYTES + 32)}),
                Some(1_600)
            ),
            Fit::Repair
        ));
        assert!(matches!(
            apply_at(
                &mut exec_row,
                "session.tool.progress",
                &json!({"id":"e1","metadata":{"toolCalls":[{"tool":"read","status":"completed"}]}}),
                Some(1_700)
            ),
            Fit::Applied(_)
        ));
        let mut exec_http = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"ex","type":"assistant","content":[
                    {"type":"tool","id":"e1","name":"execute","state":{"status":"running",
                     "metadata":{"toolCalls":[{"tool":"read","status":"running","input":{"filePath":"a.rs"}}]}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(exec_row)], &mut exec_http).unwrap();
        let Part::Tool(merged_exec) = &exec_http[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged_exec.metadata["toolCalls"][0]["status"], "completed");
        assert_eq!(
            merged_exec.metadata["toolCalls"][0]["input"]["filePath"],
            "a.rs"
        );
    }

    #[test]
    fn durable_tool_checkpoint_events_are_dropped_without_triggering_repair() {
        let mut row =
            crate::history::decode_message(&json!({"id":"m1","type":"assistant"})).unwrap();
        assert!(matches!(
            apply_at(
                &mut row,
                "session.tool.input.started",
                &json!({"id":"t1","name":"execute"}),
                Some(1_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut row,
                "session.tool.called",
                &json!({"id":"t1","input":{"code":"1"}}),
                Some(1_100)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut row,
                "session.tool.durable",
                &json!({"id":"t1","data":{"checkpoint":1}}),
                Some(1_200)
            ),
            Fit::Drop
        ));
    }

    #[test]
    fn merge_page_preserves_fetched_tool_ordinal_when_live_sse_replaces_active_tool() {
        let mut live =
            crate::history::decode_message(&json!({"id":"step","type":"assistant"})).unwrap();
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.input.started",
                &json!({"id":"pending","name":"read"}),
                Some(1_000)
            ),
            Fit::Applied(_)
        ));
        assert!(matches!(
            apply_at(
                &mut live,
                "session.tool.called",
                &json!({"id":"pending","input":{"filePath":"a.rs"}}),
                Some(1_500)
            ),
            Fit::Applied(_)
        ));
        // Simulate windowFilteredV1 returning an active tool with native toolOrdinal: 2
        // while live SSE state is newer (running vs streaming, or newer progress) with tool_ordinal: None.
        let mut fetched = [Arc::new(
            crate::history::decode_message(&json!({
                "id":"step","type":"assistant","time":{"completed":2_000},"content":[
                    {"type":"tool","id":"pending","name":"read","partIndex":3,"toolOrdinal":2,
                     "state":{"status":"streaming","input":{}}}
                ]
            }))
            .unwrap(),
        )];
        crate::content::merge_page(&[Arc::new(live)], &mut fetched).unwrap();
        let Part::Tool(merged) = &fetched[0].parts[0] else {
            panic!("tool part")
        };
        assert_eq!(merged.status, "running");
        assert_eq!(merged.part_index, Some(3));
        assert_eq!(merged.tool_ordinal, Some(2));
    }
}
