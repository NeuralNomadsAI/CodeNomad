//! Working-tree status and one file's diff (staged or not).
use super::{TWO_MIB, bad, repo, run, run_prefix};
use crate::{Error, Shared, files};
use axum::{
    Json,
    extract::{Path as Route, Query, State},
    http::HeaderValue,
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
};

pub(crate) const MAX_STATUS_ENTRIES: usize = 8192;
pub(crate) const TRUNCATED_HEADER: &str = "x-codenomad-git-status-truncated";
pub(crate) const LIMIT_HEADER: &str = "x-codenomad-git-status-limit";

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    path: String,
    original_path: Option<String>,
    staged_status: Option<&'static str>,
    unstaged_status: Option<&'static str>,
    staged_additions: u64,
    staged_deletions: u64,
    unstaged_additions: u64,
    unstaged_deletions: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    unstaged_whitespace_only: Option<bool>,
}
struct PrefixText {
    text: String,
    truncated: bool,
}
fn decode_nul_prefix(mut bytes: Vec<u8>, truncated: bool) -> Result<PrefixText, Error> {
    if truncated {
        match bytes.iter().rposition(|&b| b == 0) {
            Some(pos) => bytes.truncate(pos + 1),
            None => bytes.clear(),
        }
    }
    let text = super::path_text(bytes)?;
    Ok(PrefixText { text, truncated })
}
fn entry<'a>(
    map: &'a mut BTreeMap<String, Entry>,
    p: &str,
    max_entries: usize,
    truncated: &mut bool,
) -> Option<&'a mut Entry> {
    let p = files::git_relative(p).ok()?;
    if map.contains_key(&p) {
        return map.get_mut(&p);
    }
    if map.len() >= max_entries {
        *truncated = true;
        return None;
    }
    map.insert(p.clone(), Entry { path: p.clone(), ..Default::default() });
    map.get_mut(&p)
}
pub fn changes(text: &str) -> impl Iterator<Item = (&str, &str, Option<&str>)> {
    let mut fields = text.split_terminator('\0');
    std::iter::from_fn(move || {
        let status = fields.next().filter(|s| !s.is_empty())?;
        let first = fields.next()?;
        if status.starts_with(['R', 'C']) {
            Some((status, fields.next()?, Some(first)))
        } else {
            Some((status, first, None))
        }
    })
}
fn status_kind(code: &str) -> Option<&'static str> {
    match code.as_bytes().first().copied()? {
        b'A' => Some("added"),
        b'M' | b'T' => Some("modified"),
        b'D' => Some("deleted"),
        b'R' => Some("renamed"),
        b'C' => Some("copied"),
        b'U' => Some("unmerged"),
        _ => None,
    }
}
#[derive(Debug, PartialEq, Eq)]
struct RawScan {
    reached_numstat: bool,
    name_status_bytes: usize,
}
enum RawOrStat<'a> {
    Raw { code: &'a str, path: &'a str, old: Option<&'a str> },
    Stat { path: &'a str, old: Option<&'a str>, counts: Counts },
}
fn parse_raw_and_stats<'a>(text: &'a str, mut on_item: impl FnMut(RawOrStat<'a>)) -> RawScan {
    let mut fields = text.split_terminator('\0');
    let mut in_numstat = false;
    let mut name_status_bytes = 0usize;
    while let Some(head) = fields.next() {
        if head.is_empty() {
            continue;
        }
        if !in_numstat && head.starts_with(':') {
            let Some(code) = head.rsplit(' ').next().filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(first) = fields.next() else {
                break;
            };
            let (path, old) = if code.starts_with(['R', 'C']) {
                let Some(second) = fields.next() else {
                    break;
                };
                name_status_bytes =
                    name_status_bytes.saturating_add(code.len() + 1 + first.len() + 1 + second.len() + 1);
                (second, Some(first))
            } else {
                name_status_bytes = name_status_bytes.saturating_add(code.len() + 1 + first.len() + 1);
                (first, None)
            };
            on_item(RawOrStat::Raw { code, path, old });
        } else {
            in_numstat = true;
            let mut row = head.splitn(3, '\t');
            let (Some(a), Some(d), Some(p)) = (row.next(), row.next(), row.next()) else {
                continue;
            };
            let counts = count(a, d);
            let (path, old) = if p.is_empty() {
                let Some(old) = fields.next() else {
                    break;
                };
                let Some(new) = fields.next() else {
                    break;
                };
                (new, Some(old))
            } else {
                (p, None)
            };
            on_item(RawOrStat::Stat { path, old, counts });
        }
    }
    RawScan { reached_numstat: in_numstat, name_status_bytes }
}
fn scan_raw_section(text: &str) -> RawScan {
    parse_raw_and_stats(text, |_| {})
}
fn apply_raw_record(
    map: &mut BTreeMap<String, Entry>,
    code: &str,
    p: &str,
    old: Option<&str>,
    staged: bool,
    max_entries: usize,
    truncated: &mut bool,
) {
    let Some(kind) = status_kind(code) else {
        return;
    };
    if let Some(row) = entry(map, p, max_entries, truncated) {
        if staged {
            row.staged_status = Some(kind);
        } else {
            row.unstaged_status = Some(kind);
        }
        if let Some(old) = old {
            row.original_path = files::git_relative(old).ok();
        }
    }
}
fn apply_stat_record(
    map: &mut BTreeMap<String, Entry>,
    p: &str,
    old: Option<&str>,
    (a, d, _): Counts,
    staged: bool,
    max_entries: usize,
    truncated: &mut bool,
) {
    if let Some(e) = entry(map, p, max_entries, truncated) {
        if staged {
            e.staged_additions = a;
            e.staged_deletions = d;
        } else {
            e.unstaged_additions = a;
            e.unstaged_deletions = d;
        }
        if let Some(old) = old {
            e.original_path = files::git_relative(old).ok();
        }
    }
}
fn add_stats(map: &mut BTreeMap<String, Entry>, text: &str, staged: bool, max_entries: usize, truncated: &mut bool) {
    for (p, old, stat) in numstats(text) {
        apply_stat_record(map, p, old, stat, staged, max_entries, truncated);
    }
}
fn add_raw_only(map: &mut BTreeMap<String, Entry>, text: &str, staged: bool, max_entries: usize, truncated: &mut bool) {
    parse_raw_and_stats(text, |item| {
        if let RawOrStat::Raw { code, path, old } = item {
            apply_raw_record(map, code, path, old, staged, max_entries, truncated);
        }
    });
}
fn add_raw_and_stats(
    map: &mut BTreeMap<String, Entry>,
    text: &str,
    staged: bool,
    max_entries: usize,
    truncated: &mut bool,
) {
    parse_raw_and_stats(text, |item| match item {
        RawOrStat::Raw { code, path, old } => apply_raw_record(map, code, path, old, staged, max_entries, truncated),
        RawOrStat::Stat { path, old, counts } => {
            apply_stat_record(map, path, old, counts, staged, max_entries, truncated);
        }
    });
}
enum DiffSide {
    Combined(PrefixText),
    RawAndStats { raw: String, raw_truncated: bool, stats: PrefixText },
}
impl DiffSide {
    fn truncated(&self) -> bool {
        match self {
            Self::Combined(text) => text.truncated,
            Self::RawAndStats { raw_truncated, stats, .. } => *raw_truncated || stats.truncated,
        }
    }
    fn apply(&self, map: &mut BTreeMap<String, Entry>, staged: bool, max_entries: usize, truncated: &mut bool) {
        match self {
            Self::Combined(text) => add_raw_and_stats(map, &text.text, staged, max_entries, truncated),
            Self::RawAndStats { raw, stats, .. } => {
                add_raw_only(map, raw, staged, max_entries, truncated);
                add_stats(map, &stats.text, staged, max_entries, truncated);
            }
        }
    }
}
#[derive(Debug, PartialEq, Eq)]
enum WhitespaceScope {
    Skip,
    Scoped(Vec<String>),
    Unscoped,
}
fn whitespace_scope(unstaged: &DiffSide, max_entries: usize) -> WhitespaceScope {
    if unstaged.truncated() {
        return WhitespaceScope::Unscoped;
    }
    let mut map = BTreeMap::new();
    let mut truncated = false;
    unstaged.apply(&mut map, false, max_entries, &mut truncated);
    if truncated {
        return WhitespaceScope::Unscoped;
    }
    let candidates: Vec<String> = map
        .into_values()
        .filter(|e| e.unstaged_status == Some("modified") && e.unstaged_additions + e.unstaged_deletions > 0)
        .map(|e| e.path)
        .collect();
    if candidates.is_empty() {
        WhitespaceScope::Skip
    } else if candidates.len() <= MAX_WHITESPACE_PATHSPECS
        && candidates.iter().map(String::len).sum::<usize>() <= MAX_WHITESPACE_PATHSPEC_BYTES
    {
        WhitespaceScope::Scoped(candidates)
    } else {
        WhitespaceScope::Unscoped
    }
}
type Counts = (u64, u64, bool);
fn count(a: &str, d: &str) -> Counts {
    (a.parse().unwrap_or(0), d.parse().unwrap_or(0), a == "-" || d == "-")
}
fn numstats(text: &str) -> impl Iterator<Item = (&str, Option<&str>, Counts)> {
    let mut fields = text.split_terminator('\0');
    std::iter::from_fn(move || {
        let mut row = fields.next()?.splitn(3, '\t');
        let stat = count(row.next()?, row.next()?);
        let p = row.next()?;
        if p.is_empty() {
            let old = fields.next()?;
            Some((fields.next()?, Some(old), stat))
        } else {
            Some((p, None, stat))
        }
    })
}
fn simple(text: &str) -> Option<Counts> {
    let mut p = text.lines().next()?.splitn(3, '\t');
    Some(count(p.next()?, p.next()?))
}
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
async fn metadata(dir: &Path, args: &[&str]) -> Result<String, Error> {
    Ok(run(dir, args, TWO_MIB).await?.ok()?.text())
}
async fn status_metadata(dir: &Path, args: &[&str], max_bytes: usize) -> Result<PrefixText, Error> {
    let out = run_prefix(dir, args, max_bytes).await?;
    if !out.truncated && out.code != 0 {
        return Err(bad("Git read failed"));
    }
    decode_nul_prefix(out.bytes, out.truncated)
}
fn assemble_status(
    staged: &DiffSide,
    unstaged: &DiffSide,
    untracked: &PrefixText,
    whitespace: Option<&PrefixText>,
    max_entries: usize,
) -> (BTreeMap<String, Entry>, bool) {
    let mut truncated = staged.truncated() || unstaged.truncated() || untracked.truncated;
    let mut map = BTreeMap::new();
    staged.apply(&mut map, true, max_entries, &mut truncated);
    unstaged.apply(&mut map, false, max_entries, &mut truncated);
    for path in untracked.text.split_terminator('\0').filter(|s| !s.is_empty()) {
        if let Some(e) = entry(&mut map, path, max_entries, &mut truncated) {
            e.unstaged_status = Some("untracked");
        }
    }
    // Detection is a display aid: fail open on error or byte truncation so real changes stay visible.
    if let Some(w) = whitespace
        && !w.truncated
    {
        let listed: HashSet<_> = numstats(&w.text).map(|x| x.0).collect();
        for e in map.values_mut() {
            if e.unstaged_status == Some("modified")
                && e.staged_status != Some("unmerged")
                && e.unstaged_additions + e.unstaged_deletions > 0
            {
                e.unstaged_whitespace_only = Some(!listed.contains(e.path.as_str()));
            }
        }
    }
    (map, truncated)
}
const BINARY_SNIFF_BYTES: usize = 8 * 1024;
const MAX_UNTRACKED_COUNT_BYTES: usize = TWO_MIB;
#[cfg(windows)]
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
#[cfg(windows)]
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;

/// Pure-Rust equivalent of `git diff --numstat --no-index -- /dev/null <file>` for untracked
/// working-tree files. Validates `rel` lexically first, walks every path component with
/// `symlink_metadata` rejecting symlinks and Windows reparse points before any canonicalization
/// or open, opens without following links, caps reads at `max_bytes`, detects binary files via
/// a NUL byte in the first 8 KiB, and counts lines identically to Git.
fn count_untracked_file(base: &Path, rel: &str, max_bytes: usize) -> Option<Counts> {
    use std::io::Read;

    let rel = files::git_relative(rel).ok()?;
    let mut cur = base.to_path_buf();
    let mut components = Path::new(&rel).components().peekable();
    let mut has_leaf = false;
    #[cfg(unix)]
    let mut leaf_id = None;
    while let Some(comp) = components.next() {
        match comp {
            std::path::Component::Normal(part) => cur.push(part),
            _ => return None,
        }
        let meta = std::fs::symlink_metadata(&cur).ok()?;
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return None;
            }
        }
        if meta.file_type().is_symlink() {
            return None;
        }
        if components.peek().is_some() {
            if !meta.is_dir() {
                return None;
            }
        } else {
            if !meta.is_file() || meta.len() > max_bytes as u64 {
                return None;
            }
            has_leaf = true;
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                leaf_id = Some((meta.dev(), meta.ino()));
            }
        }
    }
    if !has_leaf {
        return None;
    }

    crate::files::links::guard(base, &rel).ok()?;
    let real = dunce::canonicalize(&cur).ok()?;
    if !real.starts_with(base) || real == base {
        return None;
    }

    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let mut file = opts.open(&cur).ok()?;
    let file_meta = file.metadata().ok()?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if file_meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return None;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if Some((file_meta.dev(), file_meta.ino())) != leaf_id {
            return None;
        }
    }
    if !file_meta.is_file() || file_meta.len() > max_bytes as u64 {
        return None;
    }

    let mut buf = [0u8; BINARY_SNIFF_BYTES];
    let mut total = 0usize;
    let mut newlines = 0u64;
    let mut last_byte = 0u8;
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        let chunk = &buf[..n];
        if total < BINARY_SNIFF_BYTES {
            let sniff_end = n.min(BINARY_SNIFF_BYTES - total);
            if chunk[..sniff_end].contains(&0) {
                return Some((0, 0, true));
            }
        }
        total = total.checked_add(n)?;
        if total > max_bytes {
            return None;
        }
        newlines += chunk.iter().filter(|&&b| b == b'\n').count() as u64;
        last_byte = chunk[n - 1];
    }
    if total == 0 {
        return Some((0, 0, false));
    }
    let lines = newlines + u64::from(last_byte != b'\n');
    Some((lines, 0, false))
}

const MAX_WHITESPACE_PATHSPECS: usize = 64;
const MAX_WHITESPACE_PATHSPEC_BYTES: usize = 8192;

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

async fn sniff_binary_prefix(dir: PathBuf, path: String) -> bool {
    tokio::task::spawn_blocking(move || {
        use std::io::Read;
        if crate::files::links::guard(&dir, &path).is_err() {
            return false;
        }
        let target = crate::files::links::target(&dir, &path);
        let Ok(meta) = std::fs::metadata(&target) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
        }
        let Ok(mut file) = opts.open(&target) else {
            return false;
        };
        let Ok(opened_meta) = file.metadata() else {
            return false;
        };
        if !opened_meta.is_file() {
            return false;
        }
        let mut buf = [0u8; BINARY_SNIFF_BYTES];
        let mut total = 0usize;
        while total < BINARY_SNIFF_BYTES {
            match file.read(&mut buf[total..]) {
                Ok(0) => break,
                Ok(n) => {
                    if buf[total..total + n].contains(&0) {
                        return true;
                    }
                    total += n;
                }
                Err(_) => return false,
            }
        }
        false
    })
    .await
    .unwrap_or(false)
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
    tokio::task::spawn_blocking(move || files::root(&w_root))
        .await
        .map_err(|_| bad("Selected path is unavailable"))??;
    let p = w.path.as_path();
    let filter_flags = super::config_guard::filter_disables(p).await?;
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
pub fn mime(p: &str) -> Option<&'static str> {
    Some(match p.rsplit('.').next()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        _ => return None,
    })
}
async fn blob(dir: &Path, revision: &str, sub: &str, max: usize) -> Result<Option<Vec<u8>>, Error> {
    let args = if sub == "cat-file" { vec![sub, "-p", revision] } else { vec![sub, revision] };
    let result = run(dir, &args, max).await?;
    if result.code == 0 { Ok(Some(result.bytes)) } else { Ok(None) }
}
async fn git_link(dir: &Path, path: &str, head: bool) -> Result<bool, Error> {
    let args =
        if head { vec!["ls-tree", "-z", "HEAD", "--", path] } else { vec!["ls-files", "--stage", "-z", "--", path] };
    let output = run(dir, &args, TWO_MIB).await?;
    Ok(output.code == 0
        && output.bytes.split(|byte| *byte == 0).any(|record| {
            let mut fields = record.splitn(2, |byte| *byte == b'\t');
            fields.next().is_some_and(|meta| meta.starts_with(b"120000 ")) && fields.next() == Some(path.as_bytes())
        }))
}
async fn working_tree_side(dir: PathBuf, path: String, max: usize) -> Result<Option<Vec<u8>>, Error> {
    tokio::task::spawn_blocking(move || {
        let candidate = crate::files::links::target(&dir, &path);
        if let Ok(target) = std::fs::read_link(candidate) {
            let bytes = target.as_os_str().as_encoded_bytes();
            if bytes.len() > max {
                return Err(bad("Selected file is too large to attach"));
            }
            return Ok(Some(bytes.to_vec()));
        }
        crate::files::links::read_lenient(&dir, &path, max)
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))?
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffQuery {
    path: String,
    original_path: Option<String>,
    scope: String,
}
pub async fn diff(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Query(q): Query<DiffQuery>,
) -> Result<Json<Value>, Error> {
    let w = repo(&app, &id, &slug).await?;
    let p = files::git_relative(&q.path)?;
    let old = q.original_path.as_deref().filter(|p| !p.is_empty()).map(files::git_relative).transpose()?;
    let stage = match q.scope.as_str() {
        "staged" => true,
        "unstaged" => false,
        _ => return Err(bad("Invalid diff scope")),
    };
    let _slot = app.file_reader.acquire().await.unwrap();
    let (w_guard, p_guard, old_guard) = (w.clone(), p.clone(), old.clone());
    let working_link = tokio::task::spawn_blocking(move || -> Result<bool, Error> {
        files::root(&w_guard)?;
        crate::files::links::guard(&w_guard.path, &p_guard)?;
        if let Some(old) = &old_guard {
            crate::files::links::guard(&w_guard.path, old)?;
        }
        Ok(!stage
            && std::fs::symlink_metadata(w_guard.path.join(p_guard)).is_ok_and(|meta| meta.file_type().is_symlink()))
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))??;
    let mut output = json!({"path":p,"originalPath":old,"scope":q.scope,"before":"","after":"","isBinary":false});
    let image = mime(&p);
    let current = format!(":./{p}");

    if image.is_none() && !working_link {
        let filter_flags = super::config_guard::filter_disables(&w.path).await?;
        let mut args = diff_args(&filter_flags, &["--numstat", "--find-renames", "--find-copies"], &[]);
        if stage {
            args.push("--cached");
        }
        args.extend(["--", &p]);
        if let Some(old) = &old
            && old != &p
        {
            args.push(old);
        }
        let (before, after) = if stage {
            let head_rev = format!("HEAD:./{}", old.as_deref().unwrap_or(&p));
            let (meta_res, before_res, after_res) = tokio::join!(
                metadata(&w.path, &args),
                blob(&w.path, &head_rev, "show", TWO_MIB),
                blob(&w.path, &current, "cat-file", TWO_MIB),
            );
            let binary = simple(&meta_res?);
            if binary.is_some_and(|v| v.2) {
                output["isBinary"] = json!(true);
                return Ok(Json(output));
            }
            (before_res?, after_res?)
        } else {
            let (meta_res, before_res, after_res) = tokio::join!(
                metadata(&w.path, &args),
                blob(&w.path, &current, "cat-file", TWO_MIB),
                working_tree_side(w.path.clone(), p.clone(), TWO_MIB),
            );
            let binary = simple(&meta_res?);
            if binary.is_some_and(|v| v.2) {
                output["isBinary"] = json!(true);
                return Ok(Json(output));
            }
            if binary.is_none() {
                if let Ok(Some(bytes)) = &after_res {
                    if bytes[..bytes.len().min(BINARY_SNIFF_BYTES)].contains(&0) {
                        output["isBinary"] = json!(true);
                        return Ok(Json(output));
                    }
                } else if after_res.is_err() && sniff_binary_prefix(w.path.clone(), p.clone()).await {
                    output["isBinary"] = json!(true);
                    return Ok(Json(output));
                }
            }
            let mut before = before_res?;
            if before.is_none()
                && let Some(old) = &old
            {
                before = blob(&w.path, &format!(":./{old}"), "cat-file", TWO_MIB).await?;
            }
            (before, after_res?)
        };
        let output = tokio::task::spawn_blocking(move || {
            super::sides(&mut output, None, before, after);
            output
        })
        .await
        .map_err(|_| bad("Selected path is unavailable"))?;
        app.workspace(&id)?;
        return Ok(Json(output));
    }

    let regular_bound = if image.is_some() { files::MAX } else { TWO_MIB };
    let (before_link, after_link) = if stage && image.is_some() {
        (git_link(&w.path, old.as_deref().unwrap_or(&p), true).await?, git_link(&w.path, &p, false).await?)
    } else {
        let before = git_link(&w.path, &p, false).await?
            || if let Some(old) = &old { git_link(&w.path, old, false).await? } else { false };
        (before, working_link)
    };
    let linked = before_link || after_link;
    let image = image.filter(|_| !linked);
    let before_bound = if before_link { TWO_MIB } else { regular_bound };
    let after_bound = if after_link { TWO_MIB } else { regular_bound };
    let mut before = if stage {
        blob(&w.path, &format!("HEAD:./{}", old.as_deref().unwrap_or(&p)), "show", before_bound).await?
    } else {
        blob(&w.path, &current, "cat-file", before_bound).await?
    };
    if !stage
        && before.is_none()
        && let Some(old) = &old
    {
        before = blob(&w.path, &format!(":./{old}"), "cat-file", before_bound).await?;
    }
    let after = if stage {
        blob(&w.path, &current, "cat-file", after_bound).await?
    } else {
        working_tree_side(w.path.clone(), p.clone(), after_bound).await?
    };
    let output = tokio::task::spawn_blocking(move || {
        let is_text = |bytes: &[u8]| !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok();
        let before = before.filter(|bytes| !linked || before_link || is_text(bytes));
        let after = after.filter(|bytes| !linked || after_link || is_text(bytes));
        super::sides(&mut output, image, before, after);
        output
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))?;
    app.workspace(&id)?;
    Ok(Json(output))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(text: &str, truncated: bool) -> PrefixText {
        PrefixText { text: text.to_owned(), truncated }
    }

    fn combined(text: &str, truncated: bool) -> DiffSide {
        DiffSide::Combined(pt(text, truncated))
    }

    #[test]
    fn decode_nul_prefix_trims_to_last_complete_record_boundary() {
        let truncated = decode_nul_prefix(b"a.txt\0b.txt\0partial_utf8_\xC3".to_vec(), true).unwrap();
        assert!(truncated.truncated);
        assert_eq!(truncated.text, "a.txt\0b.txt\0");

        let no_nul = decode_nul_prefix(b"only_partial_without_nul".to_vec(), true).unwrap();
        assert!(no_nul.truncated);
        assert!(no_nul.text.is_empty());

        let exact = decode_nul_prefix(b"a.txt\0".to_vec(), false).unwrap();
        assert!(!exact.truncated);
        assert_eq!(exact.text, "a.txt\0");
        assert!(decode_nul_prefix(b"bad-\xFF\0".to_vec(), false).is_err());
    }

    #[test]
    fn changes_and_numstats_ignore_incomplete_trailing_records_on_truncation() {
        // Cut right after status code or rename source path.
        assert_eq!(changes("M\0a.rs\0M\0").collect::<Vec<_>>(), vec![("M", "a.rs", None)]);
        assert_eq!(
            changes("R100\0old.rs\0new.rs\0R100\0orphan.rs\0").collect::<Vec<_>>(),
            vec![("R100", "new.rs", Some("old.rs"))]
        );
        assert_eq!(
            numstats("3\t1\ta.rs\x004\t0\t\0old.rs\0new.rs\x005\t2\t\0orphan.rs\0").collect::<Vec<_>>(),
            vec![("a.rs", None, (3, 1, false)), ("new.rs", Some("old.rs"), (4, 0, false))]
        );
    }

    #[test]
    fn add_raw_and_stats_parses_all_kinds_renames_copies_and_truncates_safely() {
        let full = concat!(
            ":000000 100644 0 1 A\0added.rs\0",
            ":100644 100644 1 2 M\0mod.rs\0",
            ":100644 120000 1 2 T\0type.rs\0",
            ":100644 000000 1 0 D\0del.rs\0",
            ":100644 100644 1 2 R095\0old.rs\0new.rs\0",
            ":100644 100644 1 2 C100\0src.rs\0copy.rs\0",
            ":000000 000000 0 0 U\0conflict.rs\0",
            ":100644 100755 3 3 M\0script.sh\0",
            ":160000 160000 4 5 M\0submod\0",
            ":100644 100644 1 2 M\0bin.dat\0",
            "3\t0\tadded.rs\0",
            "2\t1\tmod.rs\0",
            "1\t1\ttype.rs\0",
            "0\t4\tdel.rs\0",
            "4\t2\t\0old.rs\0new.rs\0",
            "1\t0\t\0src.rs\0copy.rs\0",
            "0\t0\tscript.sh\0",
            "1\t1\tsubmod\0",
            "-\t-\tbin.dat\0",
        );
        let mut map = BTreeMap::new();
        let mut truncated = false;
        add_raw_and_stats(&mut map, full, true, 32, &mut truncated);
        assert!(!truncated);
        assert_eq!(map.len(), 10);
        assert_eq!(map["added.rs"].staged_status, Some("added"));
        assert_eq!(map["added.rs"].staged_additions, 3);
        assert_eq!(map["mod.rs"].staged_status, Some("modified"));
        assert_eq!(map["mod.rs"].staged_additions, 2);
        assert_eq!(map["mod.rs"].staged_deletions, 1);
        assert_eq!(map["type.rs"].staged_status, Some("modified"));
        assert_eq!(map["del.rs"].staged_status, Some("deleted"));
        assert_eq!(map["del.rs"].staged_deletions, 4);
        assert_eq!(map["new.rs"].staged_status, Some("renamed"));
        assert_eq!(map["new.rs"].original_path.as_deref(), Some("old.rs"));
        assert_eq!(map["new.rs"].staged_additions, 4);
        assert_eq!(map["new.rs"].staged_deletions, 2);
        assert_eq!(map["copy.rs"].staged_status, Some("copied"));
        assert_eq!(map["copy.rs"].original_path.as_deref(), Some("src.rs"));
        assert_eq!(map["copy.rs"].staged_additions, 1);
        assert_eq!(map["conflict.rs"].staged_status, Some("unmerged"));
        assert_eq!(map["script.sh"].staged_status, Some("modified"));
        assert_eq!(map["script.sh"].staged_additions, 0);
        assert_eq!(map["script.sh"].staged_deletions, 0);
        assert_eq!(map["submod"].staged_status, Some("modified"));
        assert_eq!(map["submod"].staged_additions, 1);
        assert_eq!(map["submod"].staged_deletions, 1);
        assert_eq!(map["bin.dat"].staged_status, Some("modified"));
        assert_eq!(map["bin.dat"].staged_additions, 0);
        assert_eq!(map["bin.dat"].staged_deletions, 0);

        // Truncated raw record at EOF (missing path or missing rename destination) stops cleanly.
        let trunc_raw_path = ":100644 100644 1 2 M\0ok.rs\0:100644 100644 1 2 M\0";
        let mut map_trunc_path = BTreeMap::new();
        add_raw_and_stats(&mut map_trunc_path, trunc_raw_path, false, 32, &mut truncated);
        assert_eq!(map_trunc_path.len(), 1);
        assert_eq!(map_trunc_path["ok.rs"].unstaged_status, Some("modified"));
        assert_eq!(scan_raw_section(trunc_raw_path), RawScan { reached_numstat: false, name_status_bytes: 8 });

        let trunc_raw_rename = ":100644 100644 1 2 M\0ok.rs\0:100644 100644 1 2 R100\0orphan.rs\0";
        let mut map_trunc_rename = BTreeMap::new();
        add_raw_and_stats(&mut map_trunc_rename, trunc_raw_rename, false, 32, &mut truncated);
        assert_eq!(map_trunc_rename.len(), 1);
        assert!(!map_trunc_rename.contains_key("orphan.rs"));
        assert_eq!(scan_raw_section(trunc_raw_rename), RawScan { reached_numstat: false, name_status_bytes: 8 });

        // Truncated numstat rename at EOF stops cleanly while reporting reached_numstat = true.
        let trunc_stat_rename = ":100644 100644 1 2 M\0ok.rs\x001\t0\tok.rs\x009\t1\t\0orphan_stat.rs\0";
        let mut map_trunc_stat = BTreeMap::new();
        add_raw_and_stats(&mut map_trunc_stat, trunc_stat_rename, false, 32, &mut truncated);
        assert_eq!(map_trunc_stat.len(), 1);
        assert_eq!(map_trunc_stat["ok.rs"].unstaged_additions, 1);
        assert!(!map_trunc_stat.contains_key("orphan_stat.rs"));
        assert_eq!(scan_raw_section(trunc_stat_rename), RawScan { reached_numstat: true, name_status_bytes: 8 });

        // Unix paths with tabs, newlines, and leading ':' parse identically in both raw and numstat sections.
        let special = concat!(
            ":100644 100644 1 2 M\0a\tb.txt\0",
            ":100644 100644 1 2 M\0a\nb.txt\0",
            ":100644 100644 1 2 M\0:colon.txt\0",
            ":100644 100644 1 2 R100\0:old\tname.txt\0:new\nname.txt\0",
            "2\t1\ta\tb.txt\0",
            "3\t0\ta\nb.txt\0",
            "4\t2\t:colon.txt\0",
            "5\t3\t\0:old\tname.txt\0:new\nname.txt\0",
        );
        let mut parsed_raw = Vec::new();
        let mut parsed_stats = Vec::new();
        let scan = parse_raw_and_stats(special, |item| match item {
            RawOrStat::Raw { code, path, old } => parsed_raw.push((code, path, old)),
            RawOrStat::Stat { path, old, counts } => parsed_stats.push((path, old, counts)),
        });
        assert!(scan.reached_numstat);
        assert_eq!(
            parsed_raw,
            vec![
                ("M", "a\tb.txt", None),
                ("M", "a\nb.txt", None),
                ("M", ":colon.txt", None),
                ("R100", ":new\nname.txt", Some(":old\tname.txt")),
            ]
        );
        assert_eq!(
            parsed_stats,
            vec![
                ("a\tb.txt", None, (2, 1, false)),
                ("a\nb.txt", None, (3, 0, false)),
                (":colon.txt", None, (4, 2, false)),
                (":new\nname.txt", Some(":old\tname.txt"), (5, 3, false)),
            ]
        );
        #[cfg(unix)]
        {
            let mut unix_map = BTreeMap::new();
            let mut unix_trunc = false;
            add_raw_and_stats(&mut unix_map, special, false, 32, &mut unix_trunc);
            assert!(!unix_trunc);
            assert_eq!(unix_map.len(), 4);
            assert_eq!(unix_map["a\tb.txt"].unstaged_additions, 2);
            assert_eq!(unix_map["a\nb.txt"].unstaged_additions, 3);
            assert_eq!(unix_map[":colon.txt"].unstaged_additions, 4);
            assert_eq!(unix_map[":new\nname.txt"].original_path.as_deref(), Some(":old\tname.txt"));
            assert_eq!(unix_map[":new\nname.txt"].unstaged_additions, 5);
        }
    }

    #[test]
    fn whitespace_scope_falls_back_to_unscoped_when_truncated_or_over_bound() {
        // Non-modified, binary, and mode-only (0/0) files skip the whitespace pass.
        let only_del_bin_mode = combined(
            concat!(
                ":100644 000000 a 0 D\0gone.rs\0",
                ":100644 100644 a b M\0img.png\0",
                ":100644 100755 c c M\0script.sh\0",
                "0\t5\tgone.rs\0",
                "-\t-\timg.png\0",
                "0\t0\tscript.sh\0",
            ),
            false,
        );
        assert_eq!(whitespace_scope(&only_del_bin_mode, 16), WhitespaceScope::Skip);

        // Clean modified file and changed submodule pointer scope to their exact paths.
        let mod_and_sub =
            combined(":100644 100644 a b M\0a.rs\0:160000 160000 c d M\0submod\x001\t1\ta.rs\x001\t1\tsubmod\0", false);
        assert_eq!(whitespace_scope(&mod_and_sub, 16), WhitespaceScope::Scoped(vec!["a.rs".into(), "submod".into()]));

        // Byte-truncated Combined or RawAndStats unstaged diff must fall back to Unscoped.
        let trunc_combined = combined(":100644 100644 a b M\0a.rs\x001\t1\ta.rs\0", true);
        assert_eq!(whitespace_scope(&trunc_combined, 16), WhitespaceScope::Unscoped);
        let trunc_stats = DiffSide::RawAndStats {
            raw: ":100644 100644 a b M\0a.rs\0".into(),
            raw_truncated: false,
            stats: pt("1\t1\ta.rs\0", true),
        };
        assert_eq!(whitespace_scope(&trunc_stats, 16), WhitespaceScope::Unscoped);
        let trunc_raw = DiffSide::RawAndStats {
            raw: ":100644 100644 a b M\0a.rs\0".into(),
            raw_truncated: true,
            stats: pt("1\t1\ta.rs\0", false),
        };
        assert_eq!(whitespace_scope(&trunc_raw, 16), WhitespaceScope::Unscoped);
        let fit_fallback = DiffSide::RawAndStats {
            raw: ":100644 100644 a b M\0a.rs\0".into(),
            raw_truncated: false,
            stats: pt("1\t1\ta.rs\0", false),
        };
        assert_eq!(whitespace_scope(&fit_fallback, 16), WhitespaceScope::Scoped(vec!["a.rs".into()]));

        // Hitting max_entries during unstaged parsing must fall back to Unscoped so omitted files
        // are never misclassified as whitespace-only.
        let two_files =
            combined(":100644 100644 a b M\0a.rs\0:100644 100644 c d M\0b.rs\x001\t1\ta.rs\x002\t0\tb.rs\0", false);
        assert_eq!(whitespace_scope(&two_files, 1), WhitespaceScope::Unscoped);

        // Exceeding MAX_WHITESPACE_PATHSPECS falls back to Unscoped.
        let mut many = String::new();
        for i in 0..=MAX_WHITESPACE_PATHSPECS {
            many.push_str(&format!(":100644 100644 a b M\0f{i}.rs\0"));
        }
        for i in 0..=MAX_WHITESPACE_PATHSPECS {
            many.push_str(&format!("1\t0\tf{i}.rs\0"));
        }
        assert_eq!(whitespace_scope(&combined(&many, false), 256), WhitespaceScope::Unscoped);

        // Exceeding MAX_WHITESPACE_PATHSPEC_BYTES with few long paths also falls back to Unscoped.
        let long_dir = "d/".repeat(1000); // 2000 bytes (< 4096 relative path limit)
        let mut wide_raw = String::new();
        let mut wide_stats = String::new();
        for i in 0..5 {
            let path = format!("{long_dir}f{i}.rs");
            wide_raw.push_str(&format!(":100644 100644 a b M\0{path}\0"));
            wide_stats.push_str(&format!("1\t0\t{path}\0"));
        }
        wide_raw.push_str(&wide_stats);
        assert_eq!(whitespace_scope(&combined(&wide_raw, false), 16), WhitespaceScope::Unscoped);
    }

    #[test]
    fn a_staged_type_change_is_a_visible_status_entry() {
        let empty = combined("", false);
        let (map, _) = assemble_status(
            &combined(":100644 120000 a b T\0type.txt\x001\t1\ttype.txt\0", false),
            &empty,
            &pt("", false),
            None,
            16,
        );
        assert_eq!(map["type.txt"].staged_status, Some("modified"));
        assert_eq!(map["type.txt"].staged_additions, 1);
        assert_eq!(map["type.txt"].staged_deletions, 1);
    }

    #[test]
    fn assemble_status_bounds_entries_preserves_staged_updates_and_fails_open_on_truncated_whitespace() {
        let staged = combined(":100644 100644 a b M\0staged.rs\x002\t1\tstaged.rs\0", false);
        let unstaged = combined(
            ":100644 100644 a b M\0staged.rs\0:100644 100644 c d M\0dirty.rs\x003\t0\tstaged.rs\x005\t2\tdirty.rs\0",
            false,
        );
        let untracked = pt("u1.txt\0u2.txt\0u3.txt\0u4.txt\0", false);

        // Cap at 3 entries: staged.rs + dirty.rs + u1.txt fit; u2..u4 trigger truncation.
        let (map, truncated) = assemble_status(&staged, &unstaged, &untracked, None, 3);
        assert!(truncated);
        assert_eq!(map.len(), 3);
        assert_eq!(map["staged.rs"].staged_status, Some("modified"));
        assert_eq!(map["staged.rs"].unstaged_status, Some("modified"));
        assert_eq!(map["staged.rs"].staged_additions, 2);
        assert_eq!(map["staged.rs"].unstaged_additions, 3);
        assert_eq!(map["dirty.rs"].unstaged_additions, 5);
        assert_eq!(map["u1.txt"].unstaged_status, Some("untracked"));

        // Truncated `--ignore-all-space` output must fail open (never hide real changes).
        let ws_truncated = pt("", true);
        let (map_fail_open, _) = assemble_status(&staged, &unstaged, &pt("", false), Some(&ws_truncated), 16);
        assert_eq!(map_fail_open["dirty.rs"].unstaged_whitespace_only, None);

        // Complete `--ignore-all-space` output flags omitted modified files as whitespace-only.
        let ws_complete = pt("3\t0\tstaged.rs\0", false);
        let (map_ws, truncated_ws) = assemble_status(&staged, &unstaged, &pt("", false), Some(&ws_complete), 16);
        assert!(!truncated_ws);
        assert_eq!(map_ws["staged.rs"].unstaged_whitespace_only, Some(false));
        assert_eq!(map_ws["dirty.rs"].unstaged_whitespace_only, Some(true));
    }

    #[test]
    fn count_untracked_file_matches_git_numstat_and_rejects_links_and_special_paths() {
        let top = crate::shared::test_dir("untracked-line-counter");
        let repo = top.join("repo");
        let outside = top.join("outside");
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        let base = dunce::canonicalize(&repo).unwrap();

        std::fs::write(base.join("empty.txt"), b"").unwrap();
        std::fs::write(base.join("single_nl.txt"), b"\n").unwrap();
        std::fs::write(base.join("trailing_nl.txt"), b"one\ntwo\n").unwrap();
        std::fs::write(base.join("no_trailing_nl.txt"), b"one\ntwo").unwrap();
        std::fs::write(base.join("single_no_nl.txt"), b"solo").unwrap();
        std::fs::write(base.join("crlf_nl.txt"), b"a\r\nb\r\n").unwrap();
        std::fs::write(base.join("crlf_no_nl.txt"), b"a\r\nb").unwrap();
        std::fs::write(base.join("sub/nested.txt"), b"x\ny\nz\n").unwrap();
        std::fs::write(base.join("binary.bin"), b"header\0payload\nline2\n").unwrap();
        let mut late_nul = vec![b'a'; BINARY_SNIFF_BYTES];
        late_nul.push(b'\n');
        late_nul.push(0);
        std::fs::write(base.join("late_nul.txt"), &late_nul).unwrap();
        std::fs::write(base.join("oversized.txt"), vec![b'x'; 64]).unwrap();
        std::fs::write(outside.join("secret.txt"), b"secret\n").unwrap();

        assert_eq!(count_untracked_file(&base, "empty.txt", MAX_UNTRACKED_COUNT_BYTES), Some((0, 0, false)));
        assert_eq!(count_untracked_file(&base, "single_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((1, 0, false)));
        assert_eq!(count_untracked_file(&base, "trailing_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((2, 0, false)));
        assert_eq!(count_untracked_file(&base, "no_trailing_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((2, 0, false)));
        assert_eq!(count_untracked_file(&base, "single_no_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((1, 0, false)));
        assert_eq!(count_untracked_file(&base, "crlf_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((2, 0, false)));
        assert_eq!(count_untracked_file(&base, "crlf_no_nl.txt", MAX_UNTRACKED_COUNT_BYTES), Some((2, 0, false)));
        assert_eq!(count_untracked_file(&base, "sub/nested.txt", MAX_UNTRACKED_COUNT_BYTES), Some((3, 0, false)));
        assert_eq!(count_untracked_file(&base, "binary.bin", MAX_UNTRACKED_COUNT_BYTES), Some((0, 0, true)));
        assert_eq!(count_untracked_file(&base, "late_nul.txt", MAX_UNTRACKED_COUNT_BYTES), Some((2, 0, false)));
        assert_eq!(count_untracked_file(&base, "oversized.txt", 32), None);
        assert_eq!(count_untracked_file(&base, "sub", MAX_UNTRACKED_COUNT_BYTES), None);
        assert_eq!(count_untracked_file(&base, "../outside/secret.txt", MAX_UNTRACKED_COUNT_BYTES), None);
        std::fs::create_dir_all(base.join(".git")).unwrap();
        std::fs::write(base.join(".git/config"), b"[core]\n").unwrap();
        assert_eq!(count_untracked_file(&base, ".git/config", MAX_UNTRACKED_COUNT_BYTES), None);

        // Symlink / junction escape pointing outside the repository (and broken/missing targets)
        // must be rejected before canonicalization or open.
        #[cfg(windows)]
        {
            let junction = base.join("out-junction");
            let status = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&junction)
                .arg(&outside)
                .output()
                .unwrap();
            assert!(status.status.success(), "mklink /J failed");
            assert_eq!(count_untracked_file(&base, "out-junction", MAX_UNTRACKED_COUNT_BYTES), None);
            assert_eq!(count_untracked_file(&base, "out-junction/secret.txt", MAX_UNTRACKED_COUNT_BYTES), None);

            // Junction pointing to a removed external directory (dangling reparse point) is rejected cleanly.
            let gone = top.join("gone-outside");
            std::fs::create_dir_all(&gone).unwrap();
            let dangling_junction = base.join("dangling-junction");
            let status = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J"])
                .arg(&dangling_junction)
                .arg(&gone)
                .output()
                .unwrap();
            assert!(status.status.success(), "mklink /J dangling failed");
            std::fs::remove_dir(&gone).unwrap();
            assert_eq!(count_untracked_file(&base, "dangling-junction/secret.txt", MAX_UNTRACKED_COUNT_BYTES), None);

            if std::os::windows::fs::symlink_file(outside.join("secret.txt"), base.join("sym.txt")).is_ok() {
                assert_eq!(count_untracked_file(&base, "sym.txt", MAX_UNTRACKED_COUNT_BYTES), None);
            }
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(outside.join("secret.txt"), base.join("sym.txt")).unwrap();
            std::os::unix::fs::symlink(&outside, base.join("sym-dir")).unwrap();
            std::os::unix::fs::symlink(top.join("nonexistent-outside/file.txt"), base.join("dangling.txt")).unwrap();
            assert_eq!(count_untracked_file(&base, "sym.txt", MAX_UNTRACKED_COUNT_BYTES), None);
            assert_eq!(count_untracked_file(&base, "sym-dir", MAX_UNTRACKED_COUNT_BYTES), None);
            assert_eq!(count_untracked_file(&base, "sym-dir/secret.txt", MAX_UNTRACKED_COUNT_BYTES), None);
            assert_eq!(count_untracked_file(&base, "dangling.txt", MAX_UNTRACKED_COUNT_BYTES), None);
        }

        let _ = std::fs::remove_dir_all(&top);
    }

    #[tokio::test]
    async fn whitespace_query_starts_after_unstaged_numstat_and_fails_open() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };

        // 1. With hide_whitespace=true and a modified file, ws starts only after uc resolves
        // and receives the modified candidate paths.
        let uc_done = Arc::new(AtomicBool::new(false));
        let ws_ran = Arc::new(AtomicBool::new(false));
        let uc_done_uc = Arc::clone(&uc_done);
        let uc_done_ws = Arc::clone(&uc_done);
        let ws_ran_ws = Arc::clone(&ws_ran);
        let modified_a = ":100644 100644 a b M\0a.rs\x001\t0\ta.rs\0";
        let (uc, ws) = read_unstaged_and_whitespace(
            true,
            16,
            || async move {
                tokio::task::yield_now().await;
                uc_done_uc.store(true, Ordering::SeqCst);
                Ok(combined(modified_a, false))
            },
            |candidates| async move {
                assert!(uc_done_ws.load(Ordering::SeqCst), "ws must start strictly after uc resolves");
                assert_eq!(candidates, Some(vec!["a.rs".to_owned()]));
                ws_ran_ws.store(true, Ordering::SeqCst);
                Ok(pt("1\t0\ta.rs\0", false))
            },
        )
        .await
        .unwrap();
        assert!(ws_ran.load(Ordering::SeqCst));
        assert!(!uc.truncated());
        assert_eq!(ws.unwrap().text, "1\t0\ta.rs\0");

        // 2. When ws errors, read_unstaged_and_whitespace fails open (Ok((uc, None))).
        let modified_b = ":100644 100644 a b M\0b.rs\x002\t1\tb.rs\0";
        let (uc, ws) = read_unstaged_and_whitespace(
            true,
            16,
            || async { Ok(combined(modified_b, false)) },
            |_| async { Err(bad("simulated ws failure")) },
        )
        .await
        .unwrap();
        assert!(!uc.truncated());
        assert!(ws.is_none(), "whitespace query error must fail open");

        // 3. When hide_whitespace=true but no modified text files exist, ws is skipped.
        let ws_called = Arc::new(AtomicBool::new(false));
        let ws_called_ws = Arc::clone(&ws_called);
        let (_, ws) = read_unstaged_and_whitespace(
            true,
            16,
            || async { Ok(combined(":100644 000000 a 0 D\0gone.rs\x000\t5\tgone.rs\0", false)) },
            |_| async move {
                ws_called_ws.store(true, Ordering::SeqCst);
                Ok(pt("", false))
            },
        )
        .await
        .unwrap();
        assert!(!ws_called.load(Ordering::SeqCst));
        assert!(ws.is_none());

        // 4. When unstaged is truncated (by bytes or max_entries), ws runs unscoped (None)
        // so omitted files are never misclassified as whitespace-only.
        let saw_unscoped = Arc::new(AtomicBool::new(false));
        let saw_unscoped_ws = Arc::clone(&saw_unscoped);
        let (_, ws) = read_unstaged_and_whitespace(
            true,
            16,
            || async { Ok(combined(modified_a, true)) },
            |candidates| async move {
                assert_eq!(candidates, None, "truncated unstaged must run unscoped whitespace query");
                saw_unscoped_ws.store(true, Ordering::SeqCst);
                Ok(pt("1\t0\ta.rs\0", false))
            },
        )
        .await
        .unwrap();
        assert!(saw_unscoped.load(Ordering::SeqCst));
        assert_eq!(ws.unwrap().text, "1\t0\ta.rs\0");

        // 5. When hide_whitespace=false, ws is never invoked.
        let ws_called = Arc::new(AtomicBool::new(false));
        let ws_called_ws = Arc::clone(&ws_called);
        let (_, ws) = read_unstaged_and_whitespace(
            false,
            16,
            || async { Ok(combined(modified_a, false)) },
            |_| async move {
                ws_called_ws.store(true, Ordering::SeqCst);
                Ok(pt("", false))
            },
        )
        .await
        .unwrap();
        assert!(!ws_called.load(Ordering::SeqCst));
        assert!(ws.is_none());

        // 6. When uc errors, ws is never invoked and the error propagates.
        let ws_called = Arc::new(AtomicBool::new(false));
        let ws_called_ws = Arc::clone(&ws_called);
        let err = read_unstaged_and_whitespace(
            true,
            16,
            || async { Err(bad("uc failed")) },
            |_| async move {
                ws_called_ws.store(true, Ordering::SeqCst);
                Ok(pt("", false))
            },
        )
        .await;
        assert!(err.is_err());
        assert!(!ws_called.load(Ordering::SeqCst));
    }
}
