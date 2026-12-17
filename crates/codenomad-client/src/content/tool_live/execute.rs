use super::super::{Tool, resident_json};
use super::{LIVE_BYTES, TrimmedPatch, measure};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::mem::size_of;

pub(super) fn execute_calls(metadata: &Value) -> &[Value] {
    metadata["toolCalls"].as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn execute_files_array(metadata: &Value) -> Option<&[Value]> {
    metadata
        .get("files")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
}

#[cfg(test)]
pub(super) fn execute_files(metadata: &Value) -> &[Value] {
    execute_files_array(metadata).unwrap_or(&[])
}

fn file_entry_path(file: &Value) -> Option<&str> {
    ["file", "relativePath", "filePath", "path"]
        .into_iter()
        .find_map(|key| file[key].as_str().filter(|p| !p.is_empty()))
}

fn has_file_patch(file: &Value) -> bool {
    file.get("patch").and_then(Value::as_str).is_some()
        || file.get("diff").and_then(Value::as_str).is_some()
}

pub(super) fn merge_execute_files(
    published: Option<&[Value]>,
    live: &Tool,
    live_calls_ahead: bool,
    http_calls_ahead: bool,
) -> Option<Vec<Value>> {
    let saved = execute_files_array(&live.metadata)?;
    if http_calls_ahead {
        return None;
    }
    let use_saved = if live_calls_ahead {
        true
    } else {
        match published {
            None => !saved.is_empty(),
            Some(published) => saved.len() > published.len(),
        }
    };
    if !use_saved {
        return None;
    }
    let published = published.unwrap_or(&[]);
    let merged = saved
        .iter()
        .enumerate()
        .map(|(index, sse)| {
            let trimmed = &live.stream.trimmed_patches;
            if has_file_patch(sse) || !trimmed.iter().any(|&(i, _)| i == index) {
                return sse.clone();
            }
            let Some(path) = file_entry_path(sse) else {
                return sse.clone();
            };
            let Some(http) = published.iter().find(|http| {
                file_entry_path(http) == Some(path)
                    && http["status"] == sse["status"]
                    && http["additions"] == sse["additions"]
                    && http["deletions"] == sse["deletions"]
                    && has_file_patch(http)
            }) else {
                return sse.clone();
            };
            let mut combined = sse.clone();
            if let (Some(dst), Some(src)) = (combined.as_object_mut(), http.as_object()) {
                for key in ["patch", "diff"] {
                    // Repeated edits can have the same path and line counts.
                    if let Some(val) = src.get(key).and_then(Value::as_str)
                        && trimmed.contains(&(index, Sha256::digest(val).into()))
                    {
                        dst.insert(key.into(), val.into());
                    }
                }
            }
            combined
        })
        .collect();
    Some(merged)
}

fn drop_largest_fields(items: &mut [Value], keys: &[&str], mut over: usize) -> Vec<TrimmedPatch> {
    let mut trimmed = Vec::new();
    let mut by_size: Vec<(usize, &str, usize)> = items
        .iter()
        .enumerate()
        .flat_map(|(idx, item)| {
            let obj = item.as_object();
            keys.iter().filter_map(move |&key| {
                let value = obj?.get(key)?;
                let (nodes, bytes) = resident_json(value);
                let size = key
                    .len()
                    .saturating_add(size_of::<String>() * 2)
                    .saturating_add(nodes)
                    .saturating_add(bytes);
                Some((idx, key, size))
            })
        })
        .collect();
    by_size.sort_by(|a, b| b.2.cmp(&a.2));
    for (idx, key, size) in by_size {
        if over == 0 {
            break;
        }
        if let Some(fields) = items[idx].as_object_mut() {
            if let Some(Value::String(patch)) = fields.remove(key)
                && matches!(key, "patch" | "diff")
            {
                trimmed.push((idx, Sha256::digest(patch).into()));
                over = over.saturating_add(size_of::<TrimmedPatch>());
            }
            over = over.saturating_sub(size);
        }
    }
    trimmed
}

pub(super) fn trim_execute_progress(tool: &mut Tool) {
    if tool.name != "execute" || tool.bytes.saturating_add(tool.output_bytes) <= LIVE_BYTES {
        return;
    }
    let over = tool
        .bytes
        .saturating_add(tool.output_bytes)
        .saturating_sub(LIVE_BYTES);
    if let Some(calls) = tool
        .metadata
        .as_object_mut()
        .and_then(|fields| fields.get_mut("toolCalls"))
        .and_then(Value::as_array_mut)
    {
        drop_largest_fields(calls, &["input"], over);
        measure(tool);
    }
    if tool.bytes.saturating_add(tool.output_bytes) > LIVE_BYTES
        && let Some(files) = tool
            .metadata
            .as_object_mut()
            .and_then(|fields| fields.get_mut("files"))
            .and_then(Value::as_array_mut)
    {
        let over = tool
            .bytes
            .saturating_add(tool.output_bytes)
            .saturating_sub(LIVE_BYTES);
        tool.stream.trimmed_patches = drop_largest_fields(files, &["patch", "diff"], over);
        measure(tool);
    }
}
