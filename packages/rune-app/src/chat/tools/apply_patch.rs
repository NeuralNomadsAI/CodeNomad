use super::{TOOL_LIMIT, Tool, string, tool_diff, window};
use crate::{
    State,
    chat::actions::Display,
    screen,
    settings::{TranscriptRow, transcript_mode},
    strings::{locale, t},
};
use rune::{El, col, text};
use rune_theme_codenomad::{
    Space, catalogue,
    layout::{self, Layout},
    markdown, transcript,
};
use serde_json::Value;
use std::sync::Arc;

const FILE_LIMIT: usize = 50;

fn explicit_stats(file: &Value) -> Option<(usize, usize)> {
    let additions = file.get("additions").and_then(Value::as_u64);
    let deletions = file.get("deletions").and_then(Value::as_u64);
    if additions.is_none() && deletions.is_none() {
        return None;
    }
    Some((
        additions.unwrap_or(0).min(usize::MAX as u64) as usize,
        deletions.unwrap_or(0).min(usize::MAX as u64) as usize,
    ))
}

fn file_status(file: &Value) -> &'static str {
    match file["status"]
        .as_str()
        .or_else(|| file["type"].as_str())
        .unwrap_or_default()
    {
        "added" | "add" => "added",
        "deleted" | "delete" => "deleted",
        "modified" | "update" => "modified",
        "renamed" | "move" => "renamed",
        _ => "",
    }
}

fn diff_stats(patch: &str) -> (usize, usize) {
    let mut additions = 0usize;
    let mut deletions = 0usize;
    let mut in_hunk = false;
    let mut saw_hunk = false;
    for line in patch.lines() {
        if line.starts_with("@@") {
            in_hunk = true;
            saw_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        if line.starts_with('+') {
            additions += 1;
        } else if line.starts_with('-') {
            deletions += 1;
        }
    }
    if !saw_hunk {
        for line in patch.lines() {
            if line.starts_with("+++ ") || line.starts_with("--- ") {
                continue;
            }
            if line.starts_with('+') {
                additions += 1;
            } else if line.starts_with('-') {
                deletions += 1;
            }
        }
    }
    (additions, deletions)
}

pub(super) fn files(tool: &Tool) -> &[Value] {
    tool.metadata["files"].as_array().map_or(&[], Vec::as_slice)
}

pub(super) fn handles(tool: &Tool) -> bool {
    tool.name == "apply_patch" || (tool.name == "patch" && files(tool).len() > 1)
}

pub(super) fn patch(file: &Value) -> &str {
    string(file, &["diff", "patch"])
}

fn operation_code(status: &str) -> Option<&'static str> {
    match status {
        "added" => Some("A"),
        "deleted" => Some("D"),
        "modified" => Some("M"),
        "renamed" => Some("R"),
        _ => None,
    }
}

fn is_windows_path(path: &str) -> bool {
    matches!(
        path.as_bytes(),
        [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic()
    ) || path.starts_with("//")
        || path.contains('\\')
}

fn path_root(path: &str) -> &str {
    if let [letter, b':', b'/', ..] = path.as_bytes()
        && letter.is_ascii_alphabetic()
    {
        return &path[..3];
    }
    if let Some(after) = path.strip_prefix("//") {
        let mut parts = after.split('/');
        if let (Some(host), Some(share)) = (parts.next(), parts.next())
            && !host.is_empty()
            && !share.is_empty()
        {
            let base = 2 + host.len() + 1 + share.len();
            let end = if path.as_bytes().get(base) == Some(&b'/') {
                base + 1
            } else {
                base
            };
            return &path[..end];
        }
    }
    if path.starts_with('/') {
        return "/";
    }
    ""
}

fn patch_path_key(path: &str, directory: Option<&str>) -> String {
    let full = match directory {
        Some(dir) if path_root(path).is_empty() => format!("{dir}{path}"),
        _ => path.to_owned(),
    };
    let root = path_root(&full);
    let mut segments: Vec<&str> = Vec::new();
    for segment in full[root.len()..].split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." && segments.last().is_some_and(|last| *last != "..") {
            segments.pop();
        } else if segment != ".." || root.is_empty() {
            segments.push(segment);
        }
    }
    format!("{root}{}", segments.join("/"))
}

fn strip_prefix_case_insensitive<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_ascii()
        && let Some(head) = text.as_bytes().get(..prefix.len())
        && head.is_ascii()
    {
        return head
            .eq_ignore_ascii_case(prefix.as_bytes())
            .then(|| &text[prefix.len()..]);
    }
    let mut chars = text.char_indices();
    for expected in prefix.chars() {
        let (_, actual) = chars.next()?;
        if !actual.to_lowercase().eq(expected.to_lowercase()) {
            return None;
        }
    }
    let next = chars.next().map_or(text.len(), |(idx, _)| idx);
    Some(&text[next..])
}

fn session_directory(s: Option<&State>) -> Option<&str> {
    let (backend, directory) = crate::git::file_link_scope(s?)?;
    Some(backend.session_directory.as_deref().unwrap_or(directory))
}

fn file_change(s: Option<&State>, file: &Value, truncate_display: bool) -> (&'static str, String) {
    file_change_in(s, session_directory(s), file, truncate_display)
}

fn file_change_in(
    s: Option<&State>,
    directory: Option<&str>,
    file: &Value,
    truncate_display: bool,
) -> (&'static str, String) {
    let root = directory.map(|dir| {
        let mut normalized = dir.replace('\\', "/");
        if !normalized.ends_with('/') {
            normalized.push('/');
        }
        normalized
    });
    let windows = directory.is_some_and(is_windows_path);
    let relative = |p: &str| {
        if let Some(rel) = s.and_then(|s| super::super::links::native_file(s, p)) {
            return rel;
        }
        let normalized = p.replace('\\', "/");
        if let Some(root) = root.as_deref() {
            if windows {
                if let Some(rest) = strip_prefix_case_insensitive(&normalized, root) {
                    return rest.to_owned();
                }
            } else if let Some(rest) = normalized.strip_prefix(root) {
                return rest.to_owned();
            }
        }
        normalized
    };
    let finish = |p: String| {
        if truncate_display {
            p.chars().take(250).collect()
        } else {
            p
        }
    };
    let path = string(file, &["relativePath", "filePath", "file", "path"]);
    let patch = patch(file);
    let target = if path.is_empty() {
        String::new()
    } else {
        relative(path)
    };
    let mut status = file_status(file);
    if !target.is_empty()
        && (status == "renamed" || matches!(status, "" | "modified") && file["file"].is_string())
    {
        let header = &patch[..patch.floor_char_boundary(patch.len().min(TOOL_LIMIT))];
        let header: Vec<_> = header
            .lines()
            .take_while(|line| !tool_diff::is_hunk(line))
            .collect();
        let old = string(file, &["oldPath", "sourcePath", "oldFilePath"]);
        let old = (!old.is_empty())
            .then_some(old)
            .or_else(|| {
                header
                    .iter()
                    .find_map(|line| line.strip_prefix("rename from "))
            })
            .or_else(|| header.iter().find_map(|line| line.strip_prefix("Index: ")))
            .or_else(|| {
                header.iter().find_map(|line| {
                    line.strip_prefix("--- ").map(|old| {
                        let old = old.split('\t').next().unwrap_or(old);
                        if header.iter().any(|line| line.starts_with("diff --git ")) {
                            old.strip_prefix("a/").unwrap_or(old)
                        } else {
                            old
                        }
                    })
                })
            });
        if let Some(source_path) = old.filter(|old| !old.is_empty() && *old != "/dev/null") {
            let source = relative(source_path);
            let fold_case = windows || is_windows_path(source_path) || is_windows_path(path);
            let comparable = |value: String| {
                if fold_case {
                    value.to_lowercase()
                } else {
                    value
                }
            };
            let source_key = comparable(patch_path_key(&source, root.as_deref()));
            let target_key = comparable(patch_path_key(&target, root.as_deref()));
            let same_suffix_without_root = root.is_none()
                && (source_key.ends_with(&format!("/{target_key}"))
                    || (!path_root(&target_key).is_empty()
                        && path_root(&source_key).is_empty()
                        && target_key.ends_with(&format!("/{source_key}"))));
            if status == "renamed" || (source_key != target_key && !same_suffix_without_root) {
                status = "renamed";
                return (status, format!("{} → {}", finish(source), finish(target)));
            }
        }
    }
    (status, finish(target))
}

fn file_copy_text(s: Option<&State>, file: &Value) -> String {
    file_copy_text_in(s, session_directory(s), file)
}

fn file_copy_text_in(s: Option<&State>, directory: Option<&str>, file: &Value) -> String {
    let diff = patch(file);
    let (status, target) = file_change_in(s, directory, file, false);
    if let Some(code) = operation_code(status)
        && !target.is_empty()
    {
        if diff.is_empty() {
            format!("{code} {target}")
        } else {
            format!("{code} {target}\n{diff}")
        }
    } else {
        diff.to_owned()
    }
}

pub(super) fn has_patch(tool: &Tool) -> bool {
    let mut remaining = TOOL_LIMIT;
    for file in files(tool).iter().take(FILE_LIMIT) {
        let (status, target) = file_change(None, file, true);
        if operation_code(status).is_some() && !target.is_empty() {
            return true;
        }
        for ch in patch(file).chars() {
            if !ch.is_whitespace() || remaining < ch.len_utf16() {
                return true;
            }
            remaining -= ch.len_utf16();
        }
    }
    files(tool).len() > FILE_LIMIT
}

pub(super) fn copy_all(s: Option<&State>, tool: &Tool) -> Option<String> {
    let source = files(tool)
        .iter()
        .map(|file| file_copy_text(s, file))
        .filter(|source| !source.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (!source.is_empty()).then_some(source)
}

pub(super) fn title(tool: &Tool) -> String {
    let name = super::format::label(&tool.name);
    let count = files(tool).len();
    if count == 0 {
        return name;
    }
    catalogue::format(
        locale(),
        if count == 1 {
            "toolCall.applyPatch.title.withFileCount.one"
        } else {
            "toolCall.applyPatch.title.withFileCount.other"
        },
        &[("tool", &name), ("count", &count.to_string())],
    )
}

fn matches_diagnostic_path(file: &Value, diagnostics: &[String]) -> bool {
    if diagnostics.is_empty() {
        return false;
    }
    let candidates = [
        string(file, &["relativePath"]),
        string(file, &["filePath", "file", "path"]),
    ];
    candidates.iter().any(|cand| {
        if cand.is_empty() {
            return false;
        }
        let norm = cand.replace('\\', "/");
        diagnostics.iter().any(|diag| {
            norm == *diag
                || norm.ends_with(&format!("/{diag}"))
                || diag.ends_with(&format!("/{norm}"))
        })
    })
}

pub(super) fn view(
    s: &State,
    message: &str,
    key: &str,
    tool: &Arc<Tool>,
    query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
) -> Option<El> {
    let include_diagnostics = transcript_mode(s, TranscriptRow::Diagnostics) != "hidden";
    view_files(s, message, key, tool, query, include_diagnostics)
}

pub(super) fn view_files(
    s: &State,
    message: &str,
    key: &str,
    tool: &Arc<Tool>,
    query: Option<rune_theme_codenomad::timeline::search::Query<'_>>,
    include_diagnostics: bool,
) -> Option<El> {
    let changes = files(tool);
    let mut diag_paths: Vec<(&String, String)> = Vec::new();
    let mut diag_paths_truncated = false;
    if include_diagnostics && let Some(map) = tool.metadata["diagnostics"].as_object() {
        let mut probe_keys = 0usize;
        let mut probe_entries = 0usize;
        for (path, value) in map {
            probe_keys += 1;
            if diag_paths.len() >= FILE_LIMIT || probe_keys > 10_000 || probe_entries >= 10_000 {
                diag_paths_truncated = true;
                break;
            }
            if path.len() > 4096 {
                continue;
            }
            let Some(entries) = value.as_array() else {
                continue;
            };
            let mut has_message = false;
            for entry in entries {
                if probe_entries >= 10_000 {
                    diag_paths_truncated = true;
                    break;
                }
                probe_entries += 1;
                if entry["message"].is_string() {
                    has_message = true;
                    break;
                }
            }
            if has_message {
                diag_paths.push((path, path.replace('\\', "/")));
            }
        }
    }
    let diagnostics: Vec<String> = diag_paths.iter().map(|(_, norm)| norm.clone()).collect();
    let mut selected: Vec<(Option<usize>, Option<&Value>, Option<&str>)> = Vec::new();
    let mut known_paths: Vec<String> = Vec::new();
    let mut scanned = 0usize;
    let mut scanned_chars = 0usize;
    let mut truncated = diag_paths_truncated;
    for (index, file) in changes.iter().enumerate() {
        if selected.len() >= FILE_LIMIT || scanned >= 10_000 {
            truncated = true;
            break;
        }
        scanned += 1;
        let diff = patch(file);
        let status = file_status(file);
        let probe_limit = TOOL_LIMIT.saturating_sub(scanned_chars);
        let probe_end = diff.floor_char_boundary(diff.len().min(probe_limit));
        let prefix = &diff[..probe_end];
        scanned_chars = scanned_chars.saturating_add(prefix.len());
        let has_diff = prefix.chars().any(|c| !c.is_whitespace()) || probe_end < diff.len();
        let has_explicit_op = matches!(status, "added" | "deleted" | "modified" | "renamed");
        if has_diff
            || has_explicit_op
            || explicit_stats(file).is_some()
            || matches_diagnostic_path(file, &diagnostics)
        {
            for field in ["relativePath", "filePath", "file", "path"] {
                let p = string(file, &[field]);
                if !p.is_empty() {
                    known_paths.push(p.replace('\\', "/"));
                }
            }
            selected.push((Some(index), Some(file), None));
        }
    }
    for (raw, norm) in &diag_paths {
        if selected.len() >= FILE_LIMIT {
            truncated = true;
            break;
        }
        let already = known_paths.iter().any(|known| {
            known == norm
                || known.ends_with(&format!("/{norm}"))
                || norm.ends_with(&format!("/{known}"))
        });
        if !already {
            known_paths.push(norm.clone());
            selected.push((None, None, Some(raw.as_str())));
        }
    }
    let search_active = query.is_some_and(|q| q.active);
    let mut remaining = super::super::document::search_limit_for(s, key, query);
    let mut diag_remaining = 100usize;
    let mut diag_scanned = 0usize;
    let mut diag_matched_keys: Vec<String> = Vec::new();
    let mut rendered = 0;
    let multi_file = selected.len() > 1;
    let mut view = col().full_width().separate(Space::Sm);
    for (display_idx, (index_opt, file_opt, synth_path)) in selected.into_iter().enumerate() {
        let patch = file_opt.map_or("", patch);
        let path = file_opt
            .map(|f| string(f, &["relativePath", "filePath", "file", "path"]))
            .or(synth_path)
            .unwrap_or_default();
        let rel_path = file_opt.map_or("", |f| string(f, &["relativePath"]));
        let file_path = file_opt.map_or("", |f| string(f, &["filePath", "file", "path"]));
        let card_key = match index_opt {
            Some(index) => format!("{key}-patch-{index}"),
            None => format!("{key}-diag-file-{display_idx}"),
        };
        let label = match file_opt {
            Some(file) => label(s, file, display_idx),
            None => {
                let normalized = super::super::links::native_file(s, path)
                    .unwrap_or_else(|| path.replace('\\', "/"));
                let short: String = normalized.chars().take(250).collect();
                catalogue::format(
                    locale(),
                    "toolCall.diff.label.withPath",
                    &[("path", &short)],
                )
            }
        };
        let heading = if super::super::links::native_file(s, path).is_some() {
            super::super::links::button(
                s,
                path.to_owned(),
                rune_theme_codenomad::button::Button::secondary(&label),
            )
            .key(format!("{card_key}-file"))
        } else {
            text(label.clone()).wrap()
        };
        let toggle_key = format!("toggle-{card_key}");
        let file_expanded =
            !multi_file || search_active || s.transcript_display.expanded(&toggle_key, true);
        let stats = if !patch.is_empty() {
            let parsed = diff_stats(patch);
            if parsed == (0, 0) {
                file_opt.and_then(explicit_stats).or(Some(parsed))
            } else {
                Some(parsed)
            }
        } else {
            file_opt.and_then(explicit_stats)
        };
        let toggle = multi_file.then(|| {
            let key_for_toggle = toggle_key.clone();
            (
                toggle_key,
                label,
                file_expanded,
                Box::new(screen::action(&s.input_scope, move |s: &mut State| {
                    Display::set_expanded(s, &key_for_toggle, !file_expanded);
                })) as Box<dyn Fn(&mut State)>,
            )
        });
        rendered += 1;
        let inline_diag = include_diagnostics
            .then(|| {
                super::diagnostics::inline_for_file(
                    s,
                    &card_key,
                    tool,
                    &[file_path, rel_path, path],
                    &mut diag_remaining,
                    &mut diag_scanned,
                    &mut diag_matched_keys,
                )
            })
            .flatten();
        if patch.is_empty() || remaining == 0 {
            truncated |= !patch.is_empty();
            view = view.child(transcript::patch_file_card(
                card_key,
                toggle,
                heading,
                stats,
                None,
                file_expanded.then_some(inline_diag).flatten(),
            ));
            continue;
        }
        let (Some(index), Some(file)) = (index_opt, file_opt) else {
            view = view.child(transcript::patch_file_card(
                card_key,
                toggle,
                heading,
                stats,
                None,
                file_expanded.then_some(inline_diag).flatten(),
            ));
            continue;
        };
        let mut units = patch.encode_utf16();
        let used = units.by_ref().take(remaining).count();
        let complete = units.next().is_none();
        let body = if file_expanded {
            let fallback = || {
                let snapshot = tool.clone();
                col()
                    .full_width()
                    .separate(Space::Sm)
                    .child(
                        layout::action_row().child(
                            markdown::copy_button(
                                t("toolCall.diff.copyPatch"),
                                screen::action_tx(&s.input_scope, move |s, tx| {
                                    s.transcript_display.children.cancel_copy();
                                    if let Some(file) = files(&snapshot).get(index) {
                                        tx.copy(file_copy_text(Some(s), file));
                                    }
                                }),
                            )
                            .key(format!("{card_key}-copy-patch")),
                        ),
                    )
                    .child(crate::chat::reading::inner_scroller(
                        rune_theme_codenomad::tool_card::tool_pane(
                            window(s, card_key.clone(), &[patch], remaining, |shown, units| {
                                rune_theme_codenomad::tool_card::search_code(
                                    shown,
                                    "diff",
                                    units <= TOOL_LIMIT,
                                    true,
                                    query,
                                )
                            }),
                            true,
                        ),
                        false,
                    ))
            };
            Some(
                if !search_active
                    && complete
                    && !message.starts_with("child:")
                    && tool_diff::structured_candidate(patch)
                {
                    tool_diff::patch_file_body(
                        s,
                        message,
                        &card_key,
                        tool,
                        patch,
                        path,
                        file_copy_text(Some(s), file),
                        fallback,
                    )
                } else {
                    fallback()
                },
            )
        } else {
            None
        };
        view = view.child(transcript::patch_file_card(
            card_key,
            toggle,
            heading,
            stats,
            body,
            file_expanded.then_some(inline_diag).flatten(),
        ));
        remaining -= used;
    }
    Some(view.children(truncated.then(|| text(t("toolCall.output.truncated")).role("status"))))
        .filter(|_| rendered > 0)
}

fn label(s: &State, file: &Value, index: usize) -> String {
    let (status, target) = file_change(Some(s), file, true);
    let label = if target.is_empty() {
        catalogue::format(
            locale(),
            "toolCall.applyPatch.fileFallback",
            &[("number", &(index + 1).to_string())],
        )
    } else {
        target
    };
    let label_key = match status {
        "added" => "toolCall.applyPatch.added",
        "deleted" => "toolCall.applyPatch.deleted",
        "modified" => "toolCall.applyPatch.modified",
        "renamed" => "toolCall.applyPatch.renamed",
        _ => "toolCall.diff.label.withPath",
    };
    catalogue::format(locale(), label_key, &[("path", &label)])
}

#[cfg(test)]
mod tests;
