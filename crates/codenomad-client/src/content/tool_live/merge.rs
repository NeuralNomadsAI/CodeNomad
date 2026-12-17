use super::super::{Tool, media};
use super::execute::{execute_calls, execute_files_array, merge_execute_files};
use super::{measure, no_progress};
use serde_json::Value;
use std::sync::Arc;

pub(in crate::content) fn merge(live: &Arc<Tool>, fetched: &mut Arc<Tool>, images: &mut usize) {
    let replace = match (live.status.as_str(), fetched.status.as_str()) {
        ("streaming", "streaming" | "pending") => {
            if let Some(input) = live.input.as_str()
                && (fetched.input.is_null()
                    || fetched.input.as_str().is_some_and(|prefix| {
                        input.starts_with(prefix)
                            && (input != prefix
                                || live.stream.input_gapped
                                || fetched.status == "pending")
                    }))
            {
                let snapshot = Arc::make_mut(fetched);
                snapshot.input.clone_from(&live.input);
                snapshot.stream.input_gapped = live.stream.input_gapped;
                snapshot.status.clone_from(&live.status);
                measure(snapshot);
            }
            false
        }
        ("running", "streaming" | "pending") => true,
        ("completed" | "error", "streaming" | "pending" | "running") => true,
        ("running", "running")
            if no_progress(&fetched.metadata) && !no_progress(&live.metadata) =>
        {
            // Native history can retain the initial {} after SSE-only progress.
            let snapshot = Arc::make_mut(fetched);
            snapshot.metadata = live.metadata.clone();
            snapshot.stream.clone_from(&live.stream);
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
                let live_calls_ahead = saved.len() > published.len()
                    || published.iter().zip(saved).any(|(http, sse)| {
                        http["status"] == "running" && sse["status"] != "running"
                    });
                let http_calls_ahead = published
                    .iter()
                    .zip(saved)
                    .any(|(http, sse)| sse["status"] == "running" && http["status"] != "running");
                let calls = (!saved.is_empty()).then(|| {
                    published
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
                        .collect()
                });
                let files = merge_execute_files(
                    execute_files_array(&fetched.metadata),
                    live,
                    live_calls_ahead,
                    http_calls_ahead,
                );
                if calls.is_some() || files.is_some() {
                    let snapshot = Arc::make_mut(fetched);
                    if let Some(fields) = snapshot.metadata.as_object_mut() {
                        if let Some(calls) = calls {
                            fields.insert("toolCalls".into(), Value::Array(calls));
                        }
                        if let Some(files) = files {
                            fields.insert("files".into(), Value::Array(files));
                            snapshot.stream.clone_from(&live.stream);
                        }
                    }
                    measure(snapshot);
                }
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
        media::fit_images(fetched, images);
    } else if fetched.is_active() {
        if live.is_active() && fetched.started.is_none() && live.started.is_some() {
            Arc::make_mut(fetched).started = live.started;
        }
        if fetched.ended.is_none() && live.ended.is_some() {
            Arc::make_mut(fetched).ended = live.ended;
        }
    }
}
