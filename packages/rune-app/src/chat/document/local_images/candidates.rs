use super::{
    ToolImageShadows,
    paths::{
        KnownPath, comparable, comparable_relative_windows, decode_uri_component,
        has_parent_segment, windows_path,
    },
};
use crate::{
    content::{Part, PictureSource, Tool},
    history::Row,
};
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in super::super) struct Candidate {
    pub(in super::super) paths: Vec<KnownPath>,
    pub(in super::super) source: PictureSource,
    pub(in super::super) mime: String,
    pub(in super::super) call: Option<u64>,
    pub(in super::super) origin: u64,
}

#[derive(Debug, PartialEq, Eq)]
enum Match<'a> {
    Found(&'a Candidate),
    Ambiguous,
    Miss,
}

/// Matches the literal path against completed tool images, then (for a plain path written in
/// Markdown, never one already decoded from a `file:` URL, and never after an ambiguous match)
/// its percent-decoded form.
#[cfg(test)]
pub(in super::super) fn match_local_image<'a>(
    candidates: &'a [Candidate],
    path: &str,
    decoded_fallback: bool,
) -> Option<&'a Candidate> {
    match_local_image_with_options(candidates, path, decoded_fallback, true)
}

pub(super) fn match_local_image_with_options<'a>(
    candidates: &'a [Candidate],
    path: &str,
    decoded_fallback: bool,
    allow_relative: bool,
) -> Option<&'a Candidate> {
    let available = |candidate: &'a Candidate| {
        (!matches!(candidate.source, PictureSource::Unavailable)).then_some(candidate)
    };
    match match_path(candidates, path, allow_relative) {
        Match::Found(candidate) => available(candidate),
        Match::Ambiguous => None,
        Match::Miss if decoded_fallback => {
            let decoded = decode_uri_component(path);
            if decoded.as_ref() != path {
                match match_path(candidates, decoded.as_ref(), allow_relative) {
                    Match::Found(candidate) => available(candidate),
                    Match::Ambiguous | Match::Miss => None,
                }
            } else {
                None
            }
        }
        Match::Miss => None,
    }
}

/// Exact normalized path match, or a unique relative suffix match against completed session tool
/// images (scanned newest first so re-read files resolve to their latest image).
fn match_path<'a>(candidates: &'a [Candidate], path: &str, allow_relative: bool) -> Match<'a> {
    let target = comparable(path);
    if target.is_empty() || has_parent_segment(&target) {
        return Match::Miss;
    }
    if target.starts_with('/') || windows_path(&target) {
        let mut matched: Option<&'a Candidate> = None;
        for candidate in candidates {
            if candidate
                .paths
                .iter()
                .any(|known| known.comparable == target)
            {
                if let Some(first) = matched {
                    if first.call.is_some() && first.call == candidate.call {
                        return Match::Ambiguous;
                    }
                    break;
                }
                matched = Some(candidate);
                if candidate.call.is_none() {
                    break;
                }
            }
        }
        return matched.map_or(Match::Miss, Match::Found);
    }
    if !allow_relative {
        return Match::Ambiguous;
    }
    let mut stripped = target.as_str();
    while let Some(rest) = stripped.strip_prefix("./") {
        stripped = rest;
    }
    if stripped.is_empty() || has_parent_segment(stripped) {
        return Match::Miss;
    }
    let rel = format!("/{stripped}");
    let win_stripped = comparable_relative_windows(path);
    let win_rel = win_stripped.as_deref().map(|s| format!("/{s}"));
    let mut matched_paths: HashMap<&str, (Option<u64>, bool, Option<&'a Candidate>)> =
        HashMap::new();
    for candidate in candidates {
        let mut best: Option<(&str, bool)> = None;
        for known in &candidate.paths {
            let mut known_key = known.comparable.as_str();
            while let Some(rest) = known_key.strip_prefix("./") {
                known_key = rest;
            }
            let (exact, suffix) = if known.windows {
                (
                    win_stripped.as_deref() == Some(known_key),
                    win_rel
                        .as_deref()
                        .is_some_and(|rel| known.comparable.ends_with(rel)),
                )
            } else {
                (known_key == stripped, known.comparable.ends_with(&rel))
            };
            let is_absolute = known.windows || known.comparable.starts_with('/');
            if (exact || suffix)
                && best.is_none_or(|(prev_key, prev_abs)| {
                    (is_absolute, known_key.len()) > (prev_abs, prev_key.len())
                })
            {
                best = Some((known_key, is_absolute));
            }
        }
        if let Some((key, is_absolute)) = best {
            match matched_paths.entry(key) {
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert((candidate.call, is_absolute, Some(candidate)));
                }
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    let (owner_call, prev_abs, entry) = slot.get_mut();
                    if !*prev_abs
                        || !is_absolute
                        || (owner_call.is_some() && *owner_call == candidate.call)
                    {
                        *entry = None;
                    }
                }
            }
        }
    }
    match matched_paths.len() {
        0 => Match::Miss,
        1 => match matched_paths.into_values().next() {
            Some((_, _, Some(candidate))) => Match::Found(candidate),
            Some((_, _, None)) => Match::Ambiguous,
            None => Match::Miss,
        },
        _ => Match::Ambiguous,
    }
}

fn tool_reads_input_path(tool: &Tool) -> bool {
    matches!(tool.name.as_str(), "read" | "read_file" | "view")
}

fn input_matches_picture_name(input: &KnownPath, picture_name: &KnownPath) -> bool {
    if input.comparable == picture_name.comparable {
        return true;
    }
    if picture_name.windows || picture_name.comparable.starts_with('/') {
        return false;
    }
    let mut stripped = picture_name.comparable.as_str();
    while let Some(rest) = stripped.strip_prefix("./") {
        stripped = rest;
    }
    if stripped.is_empty() || has_parent_segment(stripped) {
        return false;
    }
    if input.windows {
        comparable_relative_windows(stripped)
            .is_some_and(|win| input.comparable.ends_with(&format!("/{win}")))
    } else {
        input.comparable.ends_with(&format!("/{stripped}"))
    }
}

fn allow_input_path(
    tool: &Tool,
    picture_raw: Option<&str>,
    picture_known: Option<&KnownPath>,
    input_known: Option<&KnownPath>,
) -> bool {
    tool_reads_input_path(tool)
        && (picture_raw.is_none()
            || picture_known
                .zip(input_known)
                .is_some_and(|(name, input)| input_matches_picture_name(input, name)))
}

pub(in crate::chat) fn tool_image_paths(tool: &Tool) -> ToolImageShadows {
    if tool.status != "completed" || tool.pictures.is_empty() {
        return Box::default();
    }
    let input_raw = tool
        .input
        .get("filePath")
        .or_else(|| tool.input.get("path"))
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty());
    let input_known = input_raw.and_then(KnownPath::new);
    let image_count = tool
        .pictures
        .iter()
        .filter(|picture| picture.is_image())
        .count();
    if image_count == 0 {
        return Box::default();
    }
    let single = image_count == 1;
    let mut out = Vec::with_capacity(image_count);
    for picture in tool.pictures.iter().filter(|picture| picture.is_image()) {
        let mut paths: Vec<Box<str>> = Vec::with_capacity(if single { 2 } else { 1 });
        let picture_raw = picture.name.as_deref().filter(|value| !value.is_empty());
        let picture_known = picture_raw.and_then(KnownPath::new);
        if let Some(name) = picture_raw {
            paths.push(name.into());
        }
        let allow_input = allow_input_path(
            tool,
            picture_raw,
            picture_known.as_ref(),
            input_known.as_ref(),
        );
        if single
            && allow_input
            && let Some(path) = input_raw
            && !paths.iter().any(|existing| existing.as_ref() == path)
        {
            paths.push(path.into());
        }
        if !paths.is_empty() {
            out.push(paths.into_boxed_slice());
        }
    }
    out.into_boxed_slice()
}

pub(super) fn candidate_origin(row_id: &str, tool_id: &str, picture_index: usize) -> u64 {
    let mut hasher = DefaultHasher::new();
    row_id.hash(&mut hasher);
    0u8.hash(&mut hasher);
    tool_id.hash(&mut hasher);
    0u8.hash(&mut hasher);
    picture_index.hash(&mut hasher);
    hasher.finish()
}

fn collect_tool_candidates(row_id: &str, tool: &Tool, call: u64, out: &mut Vec<Candidate>) {
    if tool.status != "completed" || tool.pictures.is_empty() {
        return;
    }
    let input_path = tool
        .input
        .get("filePath")
        .or_else(|| tool.input.get("path"))
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.is_empty())
        .and_then(KnownPath::new);
    let image_count = tool
        .pictures
        .iter()
        .filter(|picture| picture.is_image())
        .count();
    if image_count == 0 {
        return;
    }
    let single = image_count == 1;
    for (picture_index, picture) in tool.pictures.iter().enumerate() {
        if !picture.is_image() {
            continue;
        }
        let mut paths = Vec::new();
        let picture_raw = picture.name.as_deref().filter(|value| !value.is_empty());
        let picture_known = picture_raw.and_then(KnownPath::new);
        let allow_input = allow_input_path(
            tool,
            picture_raw,
            picture_known.as_ref(),
            input_path.as_ref(),
        );
        if let Some(known) = picture_known {
            paths.push(known);
        }
        if single
            && allow_input
            && let Some(path) = input_path.as_ref()
            && !paths.contains(path)
        {
            paths.push(path.clone());
        }
        if !paths.is_empty() {
            out.push(Candidate {
                paths,
                source: picture.source.clone(),
                mime: picture.mime.clone(),
                call: Some(call),
                origin: candidate_origin(row_id, &tool.id, picture_index),
            });
        }
    }
}

pub(in super::super) fn session_candidates(messages: &[Row]) -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut next_call = 1u64;
    for row in messages.iter().rev() {
        for part in row.parts.iter().rev() {
            if let Part::Tool(tool) = part {
                collect_tool_candidates(&row.id, tool, next_call, &mut out);
                next_call += 1;
            }
        }
    }
    out
}

fn push_shadow_candidates(shadows: &ToolImageShadows, call: u64, out: &mut Vec<Candidate>) {
    for raw_paths in shadows.iter() {
        let paths: Vec<KnownPath> = raw_paths
            .iter()
            .filter_map(|raw| KnownPath::new(raw))
            .collect();
        if !paths.is_empty() {
            out.push(Candidate {
                paths,
                source: PictureSource::Unavailable,
                mime: String::new(),
                call: Some(call),
                origin: 0,
            });
        }
    }
}

pub(super) fn child_candidates(
    steps: &[(String, Arc<Tool>)],
    truncated_images: &[(Box<str>, Box<str>, ToolImageShadows)],
    dropped_images: &[ToolImageShadows],
) -> Vec<Candidate> {
    let mut out = Vec::new();
    let mut next_call = 1u64;
    for (row_id, tool) in steps.iter().rev() {
        let call = next_call;
        next_call += 1;
        if let Ok(idx) = truncated_images.binary_search_by(|(m, t, _)| {
            (m.as_ref(), t.as_ref()).cmp(&(row_id.as_str(), tool.id.as_str()))
        }) {
            push_shadow_candidates(&truncated_images[idx].2, call, &mut out);
            continue;
        }
        collect_tool_candidates(row_id, tool, call, &mut out);
    }
    for shadows in dropped_images {
        let call = next_call;
        next_call += 1;
        push_shadow_candidates(shadows, call, &mut out);
    }
    out
}
