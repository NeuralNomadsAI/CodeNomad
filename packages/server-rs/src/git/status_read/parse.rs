//! Pure Git `--raw` / `--numstat` / NUL-prefix parsing, whitespace-scope selection, and status assembly.
use super::super::preview::RawChange;
use crate::{Error, fs_util};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};

pub(super) const MAX_WHITESPACE_PATHSPECS: usize = 64;
const MAX_WHITESPACE_PATHSPEC_BYTES: usize = 8192;

pub(super) type Counts = (u64, u64, bool);

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Entry {
    pub(super) path: String,
    pub(super) original_path: Option<String>,
    pub(super) staged_status: Option<&'static str>,
    pub(super) unstaged_status: Option<&'static str>,
    pub(super) staged_additions: u64,
    pub(super) staged_deletions: u64,
    pub(super) unstaged_additions: u64,
    pub(super) unstaged_deletions: u64,
    #[serde(skip)]
    unstaged_regular: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) unstaged_whitespace_only: Option<bool>,
}

pub(super) struct PrefixText {
    pub(super) text: String,
    pub(super) truncated: bool,
}

pub(super) fn decode_nul_prefix(mut bytes: Vec<u8>, truncated: bool) -> Result<PrefixText, Error> {
    if truncated {
        match memchr::memrchr(0, &bytes) {
            Some(pos) => bytes.truncate(pos + 1),
            None => bytes.clear(),
        }
    }
    let text = super::super::path_text(bytes)?;
    Ok(PrefixText { text, truncated })
}

fn entry<'a>(
    map: &'a mut BTreeMap<String, Entry>,
    p: &str,
    max_entries: usize,
    truncated: &mut bool,
) -> Option<&'a mut Entry> {
    let p = fs_util::git_relative_cow(p).ok()?;
    if map.contains_key(p.as_ref()) {
        return map.get_mut(p.as_ref());
    }
    if map.len() >= max_entries {
        *truncated = true;
        return None;
    }
    let key = p.into_owned();
    let path = key.clone();
    Some(map.entry(key).or_insert(Entry { path, ..Default::default() }))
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
pub(super) struct RawScan {
    pub(super) reached_numstat: bool,
    pub(super) name_status_bytes: usize,
}

pub(super) enum RawOrStat<'a> {
    Raw(RawChange<'a>),
    Stat { path: &'a str, old: Option<&'a str>, counts: Counts },
}

pub(super) fn parse_raw_and_stats<'a>(text: &'a str, mut on_item: impl FnMut(RawOrStat<'a>)) -> RawScan {
    let mut fields = text.split_terminator('\0');
    let mut in_numstat = false;
    let mut name_status_bytes = 0usize;
    while let Some(head) = fields.next() {
        if head.is_empty() {
            continue;
        }
        if !in_numstat && head.starts_with(':') {
            let Some(change) = RawChange::parse(head, &mut fields) else {
                break;
            };
            name_status_bytes = name_status_bytes.saturating_add(
                change.status.len() + change.path.len() + 2 + change.old_path.map_or(0, |p| p.len() + 1),
            );
            on_item(RawOrStat::Raw(change));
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

pub(super) fn scan_raw_section(text: &str) -> RawScan {
    parse_raw_and_stats(text, |_| {})
}

fn apply_raw_record(
    map: &mut BTreeMap<String, Entry>,
    change: RawChange<'_>,
    staged: bool,
    max_entries: usize,
    truncated: &mut bool,
) {
    let Some(kind) = status_kind(change.status) else {
        return;
    };
    if let Some(row) = entry(map, change.path, max_entries, truncated) {
        if staged {
            row.staged_status = Some(kind);
        } else {
            row.unstaged_status = Some(kind);
            row.unstaged_regular = change.old_mode.starts_with("100") && change.new_mode.starts_with("100");
        }
        if let Some(old) = change.old_path {
            row.original_path = fs_util::git_relative(old).ok();
        }
    }
}

fn apply_stat_record(map: &mut BTreeMap<String, Entry>, p: &str, old: Option<&str>, (a, d, _): Counts, staged: bool) {
    if let Ok(path) = fs_util::git_relative_cow(p)
        && let Some(e) = map.get_mut(path.as_ref())
        && if staged { e.staged_status.is_some() } else { e.unstaged_status.is_some() }
    {
        if staged {
            (e.staged_additions, e.staged_deletions) = (a, d);
        } else {
            (e.unstaged_additions, e.unstaged_deletions) = (a, d);
        }
        if let Some(old) = old {
            e.original_path = fs_util::git_relative(old).ok();
        }
    }
}

fn add_stats(map: &mut BTreeMap<String, Entry>, text: &str, staged: bool) {
    for (p, old, stat) in numstats(text) {
        apply_stat_record(map, p, old, stat, staged);
    }
}

fn add_raw_only(map: &mut BTreeMap<String, Entry>, text: &str, staged: bool, max_entries: usize, truncated: &mut bool) {
    parse_raw_and_stats(text, |item| {
        if let RawOrStat::Raw(change) = item {
            apply_raw_record(map, change, staged, max_entries, truncated);
        }
    });
}

pub(super) fn add_raw_and_stats(
    map: &mut BTreeMap<String, Entry>,
    text: &str,
    staged: bool,
    max_entries: usize,
    truncated: &mut bool,
) {
    parse_raw_and_stats(text, |item| match item {
        RawOrStat::Raw(change) => apply_raw_record(map, change, staged, max_entries, truncated),
        RawOrStat::Stat { path, old, counts } => apply_stat_record(map, path, old, counts, staged),
    });
}

pub(super) enum DiffSide {
    Combined(PrefixText),
    RawAndStats { raw: String, raw_truncated: bool, stats: PrefixText },
}

impl DiffSide {
    pub(super) fn truncated(&self) -> bool {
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
                add_stats(map, &stats.text, staged);
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum WhitespaceScope {
    Skip,
    Scoped(Vec<String>),
    Unscoped,
}

pub(super) fn whitespace_scope(unstaged: &DiffSide, max_entries: usize) -> WhitespaceScope {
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

fn count(a: &str, d: &str) -> Counts {
    (a.parse().unwrap_or(0), d.parse().unwrap_or(0), a == "-" || d == "-")
}

pub(super) fn numstats(text: &str) -> impl Iterator<Item = (&str, Option<&str>, Counts)> {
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

pub(super) fn simple(text: &str) -> Option<Counts> {
    let mut p = text.lines().next()?.splitn(3, '\t');
    Some(count(p.next()?, p.next()?))
}

pub(super) fn assemble_status(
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
            if e.unstaged_regular
                && e.unstaged_status == Some("modified")
                && e.staged_status != Some("unmerged")
                && e.unstaged_additions + e.unstaged_deletions > 0
            {
                e.unstaged_whitespace_only = Some(!listed.contains(e.path.as_str()));
            }
        }
    }
    (map, truncated)
}
