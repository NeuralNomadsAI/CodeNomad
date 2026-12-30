//! Directory-based project ownership and checkout scoping for Mission RPCs.
//! Keeps Missions attached to their canonical folder and linked Git checkouts across OpenCode
//! project ID changes while isolating distinct clones of the same remote and nested projects.
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    io::ErrorKind,
    path::{Path, PathBuf},
};

use codenomad_missions::{Mission, Store};

use crate::{fs_util, worktrees::ownership};

const WORKTREES_DIR: &str = ".codenomad/worktrees/";

/// Normalizes a filesystem path string into a comparison key across platforms.
/// Windows drive, UNC, and verbatim (`\\?\` / `//?/`) forms normalize OS-independently so
/// Windows path cases remain testable on Unix hosts.
pub(super) fn canonical_key(raw: &str) -> String {
    if cfg!(unix) && raw.starts_with('/') && !raw.starts_with("//?/") {
        let path = raw.trim_end_matches('/');
        return if path.is_empty() { "/".into() } else { path.to_owned() };
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let slashed = trimmed.replace('\\', "/");
    let unprefixed = match slashed.strip_prefix("//?/") {
        Some(rest)
            if rest.len() >= 4 && rest.as_bytes()[..3].eq_ignore_ascii_case(b"unc") && rest.as_bytes()[3] == b'/' =>
        {
            Cow::Owned(format!("//{}", &rest[4..]))
        }
        Some(rest)
            if rest.len() >= 2
                && rest.as_bytes()[0].is_ascii_alphabetic()
                && rest.as_bytes()[1] == b':'
                && (rest.len() == 2 || rest.as_bytes()[2] == b'/') =>
        {
            Cow::Borrowed(rest)
        }
        _ => Cow::Borrowed(slashed.as_str()),
    };
    let s = unprefixed.as_ref();
    let b = s.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/') {
        let collapsed = collapse_slashes(s);
        let mut key = collapsed.trim_end_matches('/').to_lowercase();
        if key.len() == 2 {
            key.push('/');
        }
        return key;
    }
    if let Some(rest) = s.strip_prefix("//") {
        let collapsed = collapse_slashes(rest);
        let body = collapsed.trim_matches('/').to_lowercase();
        return if body.is_empty() { String::new() } else { format!("//{body}") };
    }
    let path = s.trim_end_matches('/');
    if path.is_empty() { "/".into() } else { path.to_owned() }
}

fn collapse_slashes(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_slash = false;
    for ch in input.chars() {
        if ch == '/' {
            if !prev_slash {
                out.push('/');
                prev_slash = true;
            }
        } else {
            out.push(ch);
            prev_slash = false;
        }
    }
    out
}

fn strip_verbatim_for_probe(raw: &str) -> Cow<'_, str> {
    let trimmed = if cfg!(unix) && raw.starts_with('/') && !raw.starts_with("//?/") { raw } else { raw.trim() };
    let Some(rest) = trimmed.strip_prefix(r"\\?\").or_else(|| trimmed.strip_prefix("//?/")) else {
        return Cow::Borrowed(trimmed);
    };
    if rest.len() >= 4
        && rest.as_bytes()[..3].eq_ignore_ascii_case(b"unc")
        && matches!(rest.as_bytes()[3], b'\\' | b'/')
    {
        let tail = &rest[4..];
        return if cfg!(windows) {
            Cow::Owned(format!(r"\\{}", tail.replace('/', r"\")))
        } else {
            Cow::Owned(format!("//{}", tail.replace('\\', "/")))
        };
    }
    let b = rest.as_bytes();
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/') {
        return Cow::Borrowed(rest);
    }
    Cow::Borrowed(trimmed)
}

fn worktrees_prefix(key: &str) -> String {
    format!("{}/{WORKTREES_DIR}", key.trim_end_matches('/'))
}

fn push_unique(list: &mut Vec<String>, value: String) {
    if !list.iter().any(|existing| existing == &value) {
        list.push(value);
    }
}

pub(super) struct ProjectScope {
    anchor: PathBuf,
    roots: HashSet<String>,
    worktrees_prefixes: Vec<String>,
    git_common: Option<PathBuf>,
    known: HashMap<String, bool>,
}

impl ProjectScope {
    pub(super) fn from_opened(canonical: &str, dir: &str) -> Self {
        let canonical_probe = strip_verbatim_for_probe(canonical);
        let dir_probe = strip_verbatim_for_probe(dir);
        let anchor_raw = if !canonical_probe.is_empty() { canonical_probe.as_ref() } else { dir_probe.as_ref() };
        let mut anchor = PathBuf::from(fs_util::paths::normalize_git_output(anchor_raw).as_ref());
        let anchor_text = anchor.to_string_lossy().into_owned();
        if fs_util::paths::admits_for(Path::new(""), &anchor, &anchor_text)
            && let Ok(checked) = crate::bench::checked_fixture_path(&anchor)
            && let Ok(real) = fs_util::paths::canonicalize(checked.as_ref())
        {
            anchor = real;
        }

        let mut scope = Self {
            anchor,
            roots: HashSet::new(),
            worktrees_prefixes: Vec::new(),
            git_common: None,
            known: HashMap::new(),
        };
        let mut insert_root = |raw: &str| {
            let key = canonical_key(raw);
            if !key.is_empty() {
                scope.roots.insert(key);
            }
            if let Some(real) = scope.probe_canonical(raw) {
                let real_key = canonical_key(&real.to_string_lossy());
                if !real_key.is_empty() {
                    scope.roots.insert(real_key);
                }
            }
        };
        insert_root(canonical);
        insert_root(dir);

        let git_common = scope.discover_common(canonical).or_else(|| scope.discover_common(dir));
        if let Some(common) = git_common {
            let linked = ownership::linked_worktree_roots(&common);
            for root in &linked {
                let key = canonical_key(&root.to_string_lossy());
                if !key.is_empty() {
                    scope.roots.insert(key);
                }
            }
            let canonical_key_lex = canonical_key(canonical);
            if !canonical_key_lex.is_empty() {
                push_unique(&mut scope.worktrees_prefixes, worktrees_prefix(&canonical_key_lex));
            }
            if let Some(real) = scope.probe_canonical(canonical) {
                let real_key = canonical_key(&real.to_string_lossy());
                if !real_key.is_empty() {
                    push_unique(&mut scope.worktrees_prefixes, worktrees_prefix(&real_key));
                }
            }
            if common.file_name().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case(".git"))
                && let Some(main_root) = common.parent()
                && linked.iter().any(|root| root == main_root)
            {
                let main_key = canonical_key(&main_root.to_string_lossy());
                if !main_key.is_empty() {
                    push_unique(&mut scope.worktrees_prefixes, worktrees_prefix(&main_key));
                }
            }
            scope.git_common = Some(common);
        }
        scope
    }

    pub(super) fn precheck(&mut self, directories: &[String]) {
        for directory in directories {
            if !self.known.contains_key(directory) {
                let owned = self.owns_directory_uncached(directory);
                self.known.insert(directory.clone(), owned);
            }
        }
    }

    pub(super) fn owns_prechecked(&self, directory: &str) -> bool {
        self.known.get(directory).copied().unwrap_or_else(|| {
            let key = canonical_key(directory);
            !key.is_empty() && self.roots.contains(&key)
        })
    }

    pub(super) fn owns_directory(&self, directory: &str) -> bool {
        if let Some(&owned) = self.known.get(directory) {
            return owned;
        }
        self.owns_directory_uncached(directory)
    }

    fn owns_directory_uncached(&self, directory: &str) -> bool {
        let key = canonical_key(directory);
        if key.is_empty() {
            return false;
        }
        if self.roots.contains(&key) {
            return true;
        }
        let Some(candidate) = self.admit_probe(directory) else {
            return self.is_deleted_internal_worktree(&key);
        };
        let Ok(checked) = crate::bench::checked_fixture_path(Path::new(candidate.as_ref())) else {
            return self.is_deleted_internal_worktree(&key);
        };
        match std::fs::symlink_metadata(checked.as_ref()) {
            Ok(_) => {
                let Ok(real) = fs_util::paths::canonicalize(checked.as_ref()) else {
                    return false;
                };
                if !fs_util::paths::admits_canonical(Path::new(""), &self.anchor, &real) {
                    return false;
                }
                let real_key = canonical_key(&real.to_string_lossy());
                if self.roots.contains(&real_key) {
                    return true;
                }
                let Some(common) = &self.git_common else {
                    return false;
                };
                ownership::strict_discover_common_directory(&real).ok().flatten().as_deref() == Some(common.as_path())
            }
            Err(err) if err.kind() == ErrorKind::NotFound => self.is_deleted_internal_worktree(&key),
            Err(_) => false,
        }
    }

    fn is_deleted_internal_worktree(&self, key: &str) -> bool {
        self.worktrees_prefixes.iter().any(|prefix| {
            key.strip_prefix(prefix).is_some_and(|rest| {
                !rest.is_empty() && rest.split('/').all(|seg| !seg.is_empty() && seg != "." && seg != "..")
            })
        })
    }

    fn admit_probe<'a>(&self, raw: &'a str) -> Option<Cow<'a, str>> {
        let normalized = fs_util::paths::normalize_git_output(raw);
        let stripped = match normalized {
            Cow::Borrowed(text) => strip_verbatim_for_probe(text),
            Cow::Owned(text) => Cow::Owned(strip_verbatim_for_probe(&text).into_owned()),
        };
        fs_util::paths::admits_for(Path::new(""), &self.anchor, stripped.as_ref()).then_some(stripped)
    }

    fn probe_canonical(&self, raw: &str) -> Option<PathBuf> {
        let candidate = self.admit_probe(raw)?;
        let checked = crate::bench::checked_fixture_path(Path::new(candidate.as_ref())).ok()?;
        let real = fs_util::paths::canonicalize(checked.as_ref()).ok()?;
        fs_util::paths::admits_canonical(Path::new(""), &self.anchor, &real).then_some(real)
    }

    fn discover_common(&self, raw: &str) -> Option<PathBuf> {
        let candidate = self.admit_probe(raw)?;
        let checked = crate::bench::checked_fixture_path(Path::new(candidate.as_ref())).ok()?;
        ownership::strict_discover_common_directory(checked.as_ref()).ok().flatten()
    }
}

fn root_directory(store: &Store, mission: &Mission) -> codenomad_missions::Result<String> {
    match store.root(&mission.id).and_then(|root_id| store.mission(&root_id)) {
        Ok(root) => Ok(root.directory),
        Err(codenomad_missions::Error::Sqlite(rusqlite::Error::QueryReturnedNoRows)) => Ok(mission.directory.clone()),
        Err(err) => Err(err),
    }
}

pub(super) fn owns_mission(store: &Store, scope: &ProjectScope, mission: &Mission) -> codenomad_missions::Result<bool> {
    if mission.parent.is_none() {
        return Ok(scope.owns_prechecked(&mission.directory));
    }
    Ok(scope.owns_prechecked(&root_directory(store, mission)?))
}

pub(super) fn filter_owned_missions(
    store: &Store,
    scope: &ProjectScope,
    missions: Vec<Mission>,
) -> codenomad_missions::Result<Vec<Mission>> {
    let by_id: HashMap<&str, &Mission> = missions.iter().map(|mission| (mission.id.as_str(), mission)).collect();
    let mut verdict: HashMap<String, bool> = HashMap::new();
    let mut kept = Vec::with_capacity(missions.len());
    for mission in &missions {
        let root_dir = if mission.parent.is_none() {
            mission.directory.clone()
        } else {
            let mut cur = mission;
            let mut steps = 0;
            let found = loop {
                let Some(parent_id) = cur.parent.as_deref() else {
                    break Some(cur.directory.clone());
                };
                steps += 1;
                if steps > missions.len() {
                    break None;
                }
                match by_id.get(parent_id) {
                    Some(parent) => cur = parent,
                    None => break None,
                }
            };
            match found {
                Some(dir) => dir,
                None => root_directory(store, mission)?,
            }
        };
        let owned = *verdict.entry(root_dir.clone()).or_insert_with(|| scope.owns_prechecked(&root_dir));
        kept.push(owned);
    }
    Ok(missions.into_iter().zip(kept).filter_map(|(mission, owned)| owned.then_some(mission)).collect())
}
