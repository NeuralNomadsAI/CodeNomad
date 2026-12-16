//! Working-tree status and one file's diff (staged or not).
mod batch;
mod diff;
mod parse;
#[cfg(test)]
mod tests;
mod untracked;

#[cfg(test)]
pub use diff::DiffQuery;
pub use diff::{diff, mime};
pub use parse::changes;

use super::{TWO_MIB, bad, config_guard, repo, run_prefix};
use crate::{Error, Shared, fs_util};
use axum::{
    Json,
    extract::{Path as Route, Query, State},
    http::HeaderValue,
    response::{IntoResponse, Response},
};
use parse::{
    DiffSide, PrefixText, WhitespaceScope, assemble_status, decode_nul_prefix, scan_raw_section, whitespace_scope,
};
use serde::Deserialize;
use serde_json::json;
use std::path::Path;
use untracked::{MAX_UNTRACKED_COUNT_BYTES, count_untracked_file};

pub(crate) const MAX_STATUS_ENTRIES: usize = 8192;
pub(crate) const TRUNCATED_HEADER: &str = "x-codenomad-git-status-truncated";
pub(crate) const LIMIT_HEADER: &str = "x-codenomad-git-status-limit";

/// Every diff read: no external diff or text conversion, submodule commits only.
const SAFE: [&str; 3] = ["--no-ext-diff", "--no-textconv", "--ignore-submodules=dirty"];
fn diff_args<'a>(filter_flags: &'a [String], flags: &[&'a str], tail: &[&'a str]) -> Vec<&'a str> {
    filter_flags
        .iter()
        .map(String::as_str)
        .chain(std::iter::once("diff"))
        .chain(flags.iter().copied())
        .chain(SAFE.iter().copied())
        .chain(tail.iter().copied())
        .collect()
}
async fn status_metadata(dir: &Path, args: &[&str], max_bytes: usize) -> Result<PrefixText, Error> {
    let out = run_prefix(dir, args, max_bytes).await?;
    if !out.truncated && out.code != 0 {
        return Err(bad("Git read failed"));
    }
    decode_nul_prefix(out.bytes, out.truncated)
}

/// Reads one diff side (staged or unstaged) via a single combined `--raw --numstat -z` pass
/// capped at `2 * max_bytes`. If the combined pass truncates, reuse its `--raw` status/rename
/// records and run only `--numstat -z` (capped at `max_bytes`) so a side never exceeds two Git
/// diffs (never more than separate `--name-status` + `--numstat` passes).
///
/// - When truncation occurred inside `--numstat`, the `--raw` section is complete and
///   `raw_truncated` preserves whether an equivalent `--name-status -z` output would exceed
///   `max_bytes`.
/// - When truncation occurred inside `--raw`, `raw_truncated` is true; under production limits
///   (`2 * 2 MiB = 4 MiB`, `MAX_STATUS_ENTRIES = 8192`), truncated `--raw` already holds at least
///   as many entries as `min(max_entries, --name-status at max_bytes)` for every path length.
async fn read_diff_side(
    dir: &Path,
    filter_flags: &[String],
    cached: bool,
    max_bytes: usize,
) -> Result<DiffSide, Error> {
    let combined_flags: &[&str] = if cached {
        &["--raw", "--numstat", "-z", "--cached", "--find-renames", "--find-copies"]
    } else {
        &["--raw", "--numstat", "-z", "--find-renames", "--find-copies"]
    };
    let combined_args = diff_args(filter_flags, combined_flags, &["--relative"]);
    let combined = status_metadata(dir, &combined_args, max_bytes.saturating_mul(2)).await?;
    if !combined.truncated {
        return Ok(DiffSide::Combined(combined));
    }
    let scan = scan_raw_section(&combined.text);
    let raw_truncated = !scan.reached_numstat || scan.name_status_bytes > max_bytes;
    let stats_flags: &[&str] = if cached {
        &["--numstat", "-z", "--cached", "--find-renames", "--find-copies"]
    } else {
        &["--numstat", "-z", "--find-renames", "--find-copies"]
    };
    let stats_args = diff_args(filter_flags, stats_flags, &["--relative"]);
    let stats = status_metadata(dir, &stats_args, max_bytes).await?;
    Ok(DiffSide::RawAndStats { raw: combined.text, raw_truncated, stats })
}

/// Runs the unstaged diff first, then (when enabled and modified tracked text files may exist)
/// starts the fail-open `--ignore-all-space` query strictly after the unstaged pass resolves
/// (`dev-docs/FILES_PANEL.md`). Falls back to an unscoped query whenever the unstaged candidate
/// list is truncated or exceeds the pathspec bound so omitted files are never misclassified.
async fn read_unstaged_and_whitespace<UcFut, WsFut>(
    hide_whitespace: bool,
    max_entries: usize,
    read_uc: impl FnOnce() -> UcFut,
    read_ws: impl FnOnce(Option<Vec<String>>) -> WsFut,
) -> Result<(DiffSide, Option<PrefixText>), Error>
where
    UcFut: std::future::Future<Output = Result<DiffSide, Error>>,
    WsFut: std::future::Future<Output = Result<PrefixText, Error>>,
{
    let uc = read_uc().await?;
    let ws = if hide_whitespace {
        match whitespace_scope(&uc, max_entries) {
            WhitespaceScope::Skip => None,
            WhitespaceScope::Scoped(candidates) => read_ws(Some(candidates)).await.ok(),
            WhitespaceScope::Unscoped => read_ws(None).await.ok(),
        }
    } else {
        None
    };
    Ok((uc, ws))
}

#[derive(Deserialize)]
pub struct StatusQuery {
    #[serde(rename = "hideWhitespace")]
    hide_whitespace: Option<String>,
}

pub async fn status(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Query(q): Query<StatusQuery>,
) -> Result<Response, Error> {
    status_with_limits(app, id, slug, q.hide_whitespace.as_deref() == Some("1"), TWO_MIB, MAX_STATUS_ENTRIES).await
}

pub(super) async fn status_with_limits(
    app: Shared,
    id: String,
    slug: String,
    hide_whitespace: bool,
    max_bytes: usize,
    max_entries: usize,
) -> Result<Response, Error> {
    let w = repo(&app, &id, &slug).await?;
    let w_root = w.clone();
    let filter_lookup = tokio::task::spawn_blocking(move || -> Result<_, Error> {
        fs_util::root(&w_root)?;
        Ok(config_guard::lookup_or_prepare(&w_root.path))
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))??;
    let p = w.path.as_path();
    let filter_flags = config_guard::finish_lookup(p, filter_lookup).await?;
    let filter_flags = filter_flags.as_slice();
    let s = read_diff_side(p, filter_flags, true, max_bytes);
    let n = status_metadata(p, &["ls-files", "--others", "--exclude-standard", "-z"], max_bytes);
    let u_and_ws = read_unstaged_and_whitespace(
        hide_whitespace,
        max_entries,
        || read_diff_side(p, filter_flags, false, max_bytes),
        |candidates| {
            let mut owned_tail: Vec<String> = Vec::with_capacity(candidates.as_ref().map_or(1, |c| c.len() + 2));
            owned_tail.push("--relative".into());
            if let Some(candidates) = candidates {
                owned_tail.push("--".into());
                owned_tail.extend(candidates);
            }
            async move {
                let tail_refs: Vec<&str> = owned_tail.iter().map(String::as_str).collect();
                let args = diff_args(filter_flags, &["--numstat", "-z", "--ignore-all-space"], &tail_refs);
                status_metadata(p, &args, max_bytes).await
            }
        },
    );
    let (s, n, (u, ws)) = tokio::try_join!(s, n, u_and_ws)?;
    let (mut map, truncated) = assemble_status(&s, &u, &n, ws.as_ref(), max_entries);
    // Keep large untracked inventories usable without spawning a git subprocess per row,
    // and keep filesystem reads off the Tokio async worker threads.
    let untracked_candidates: Vec<String> =
        map.values().filter(|e| e.unstaged_status == Some("untracked")).take(128).map(|e| e.path.clone()).collect();
    if !untracked_candidates.is_empty() {
        let base = w.path.clone();
        let counted = tokio::task::spawn_blocking(move || {
            untracked_candidates
                .into_iter()
                .filter_map(|rel| {
                    let (a, d, _) = count_untracked_file(&base, &rel, MAX_UNTRACKED_COUNT_BYTES)?;
                    Some((rel, a, d))
                })
                .collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        for (path, a, d) in counted {
            if let Some(e) = map.get_mut(&path) {
                e.unstaged_additions = a;
                e.unstaged_deletions = d;
            }
        }
    }
    app.workspace(&id)?;
    let mut result: Vec<_> = map.into_values().collect();
    result.sort_by_cached_key(|e| e.path.to_lowercase());
    let mut response = Json(json!(result)).into_response();
    if truncated {
        response.headers_mut().insert(TRUNCATED_HEADER, HeaderValue::from_static("1"));
        if let Ok(limit_val) = HeaderValue::from_str(&max_entries.to_string()) {
            response.headers_mut().insert(LIMIT_HEADER, limit_val);
        }
    }
    Ok(response)
}
