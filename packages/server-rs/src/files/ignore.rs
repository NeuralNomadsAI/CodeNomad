//! `.ignore` and `.gitignore` rule matching for workspace file search and workspace file listings.
use regex::{RegexBuilder, RegexSet, RegexSetBuilder};
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    io::Read,
    path::{Component, Path, PathBuf, Prefix},
    rc::Rc,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, SystemTime},
};

const MAX_IGNORE_FILE_BYTES: u64 = 1024 * 1024;
const MAX_RULES_PER_FILE: usize = 4_000;
const REGEX_SET_SIZE_LIMIT: usize = 4 * 1024 * 1024;
const MAX_SINGLE_RULE_SIZE_LIMIT: usize = 256 * 1024;
const MAX_GIT_POINTER_BYTES: u64 = 4096;
const MAX_CACHE_ENTRIES: usize = 512;
const FRESH_MTIME_WINDOW: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    None,
    Ignored,
    Unignored,
}

#[derive(Clone, Copy)]
struct RuleMeta {
    order: u32,
    negated: bool,
    dir_only: bool,
}

struct CompiledBucket {
    set: RegexSet,
    meta: Vec<RuleMeta>,
}

impl CompiledBucket {
    fn build_slice(patterns: &[(String, RuleMeta)]) -> Result<Self, regex::Error> {
        let sources: Vec<&str> = patterns.iter().map(|(s, _)| s.as_str()).collect();
        let set = RegexSetBuilder::new(&sources)
            .case_insensitive(cfg!(windows))
            .size_limit(REGEX_SET_SIZE_LIMIT)
            .dfa_size_limit(REGEX_SET_SIZE_LIMIT)
            .build()?;
        let meta = patterns.iter().map(|(_, m)| *m).collect();
        Ok(Self { set, meta })
    }

    fn shrink_prefix(patterns: &[(String, RuleMeta)]) -> Option<Self> {
        let mut lo = 0usize;
        let mut hi = patterns.len();
        let mut best: Option<Self> = None;
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if let Ok(bucket) = Self::build_slice(&patterns[..mid]) {
                best = Some(bucket);
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        best
    }

    fn build(patterns: Vec<(String, RuleMeta)>) -> Option<Self> {
        if patterns.is_empty() {
            return None;
        }
        match Self::build_slice(&patterns) {
            Ok(bucket) => Some(bucket),
            Err(regex::Error::CompiledTooBig(_)) => Self::shrink_prefix(&patterns),
            Err(_) => {
                // Filter out any individually invalid pattern (e.g. reversed range) once.
                let valid: Vec<(String, RuleMeta)> = patterns
                    .into_iter()
                    .filter(|(source, _)| {
                        RegexBuilder::new(source)
                            .case_insensitive(cfg!(windows))
                            .size_limit(MAX_SINGLE_RULE_SIZE_LIMIT)
                            .build()
                            .is_ok()
                    })
                    .collect();
                if valid.is_empty() {
                    return None;
                }
                match Self::build_slice(&valid) {
                    Ok(bucket) => Some(bucket),
                    Err(regex::Error::CompiledTooBig(_)) => Self::shrink_prefix(&valid),
                    Err(_) => None,
                }
            }
        }
    }

    fn best_match(&self, target: &str, is_dir: bool) -> Option<&RuleMeta> {
        let mut best: Option<&RuleMeta> = None;
        for idx in self.set.matches(target).iter() {
            let meta = &self.meta[idx];
            if meta.dir_only && !is_dir {
                continue;
            }
            if best.is_none_or(|prev| meta.order > prev.order) {
                best = Some(meta);
            }
        }
        best
    }
}

struct RuleSet {
    anchored: Option<CompiledBucket>,
    basename: Option<CompiledBucket>,
}

impl RuleSet {
    fn parse(content: &str) -> Option<Self> {
        let content = content.strip_prefix('\u{FEFF}').unwrap_or(content);
        let mut anchored = Vec::new();
        let mut basename = Vec::new();
        let mut order: u32 = 0;
        for raw in content.split('\n') {
            if (order as usize) >= MAX_RULES_PER_FILE {
                break;
            }
            if let Some(parsed) = parse_rule(raw, order) {
                if parsed.anchored {
                    anchored.push((parsed.regex_source, parsed.meta));
                } else {
                    basename.push((parsed.regex_source, parsed.meta));
                }
                order += 1;
            }
        }
        let anchored = CompiledBucket::build(anchored);
        let basename = CompiledBucket::build(basename);
        (anchored.is_some() || basename.is_some()).then_some(Self { anchored, basename })
    }

    fn check(&self, rel: &str, is_dir: bool) -> Decision {
        let anchored = self.anchored.as_ref().and_then(|b| b.best_match(rel, is_dir));
        let basename = self.basename.as_ref().and_then(|b| {
            let name = rel.rsplit('/').next().unwrap_or(rel);
            b.best_match(name, is_dir)
        });
        let winner = match (anchored, basename) {
            (Some(a), Some(b)) => Some(if a.order > b.order { a } else { b }),
            (a, b) => a.or(b),
        };
        match winner {
            Some(meta) if meta.negated => Decision::Unignored,
            Some(_) => Decision::Ignored,
            None => Decision::None,
        }
    }
}

struct CachedRuleFile {
    len: u64,
    modified: Option<SystemTime>,
    digest: [u8; 32],
    rules: Option<Arc<RuleSet>>,
}

static RULE_CACHE: LazyLock<Mutex<HashMap<PathBuf, CachedRuleFile>>> = LazyLock::new(Default::default);

pub(crate) fn invalidate_path(path: &Path) {
    let canon = if is_safe_git_pointer(&path.to_string_lossy(), path) && !path_has_unsafe_link(path, 0) {
        dunce::canonicalize(path).ok()
    } else {
        None
    };
    let mut cache = RULE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.remove(path);
    if let Some(canon) = canon {
        cache.remove(&canon);
    }
}

enum LayerScope {
    /// Ignore file lives in an ancestor directory above the workspace root; `String` is the
    /// slash-separated relative path from that ancestor to the workspace root.
    Ancestor(String),
    /// Ignore file lives at the workspace root (`""`) or in a subdirectory below it.
    Inside(String),
}

pub(crate) struct IgnoreLayer {
    scope: LayerScope,
    gitignore: Option<Arc<RuleSet>>,
    dot_ignore: Option<Arc<RuleSet>>,
    parent: Option<Rc<IgnoreLayer>>,
}

pub(crate) enum DirectoryMatcher {
    /// An ancestor directory strictly inside the workspace root is already ignored.
    IgnoredAncestry,
    Active(Option<Rc<IgnoreLayer>>),
}

impl IgnoreLayer {
    /// Loads repository-level exclusions (`.git/info/exclude`) and ancestor ignore files above
    /// `root` up to the enclosing Git repository root, if any.
    pub(crate) fn for_ancestors(
        root: &Path,
        respect_gitignore: bool,
        respect_dot_ignore: bool,
    ) -> Option<Rc<Self>> {
        if !respect_gitignore && !respect_dot_ignore {
            return None;
        }
        let canon_root = dunce::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let (repo_root, common_git_dir) = find_enclosing_git_repo(&canon_root, respect_gitignore)?;
        let mut layer: Option<Rc<Self>> = None;

        if let Some(common_git_dir) = common_git_dir {
            let info_dir = common_git_dir.join("info");
            if !path_has_unsafe_link(&info_dir, 0)
                && let Some(exclude_rules) = load_rules(&info_dir.join("exclude"))
            {
                let scope = if repo_root == canon_root {
                    LayerScope::Inside(String::new())
                } else if let Some(prefix) = slash_relative(&repo_root, &canon_root) {
                    LayerScope::Ancestor(prefix)
                } else {
                    return None;
                };
                layer = Some(Rc::new(Self {
                    scope,
                    gitignore: Some(exclude_rules),
                    dot_ignore: None,
                    parent: layer,
                }));
            }
        }

        // Collect strict ancestors between `repo_root` (inclusive) and `canon_root` (exclusive),
        // ordered from outermost (`repo_root`) to innermost (`canon_root.parent()`).
        let mut ancestors = Vec::new();
        if canon_root != repo_root {
            let mut cur = canon_root.parent();
            while let Some(dir) = cur {
                ancestors.push(dir.to_path_buf());
                if dir == repo_root {
                    break;
                }
                cur = dir.parent();
            }
            ancestors.reverse();
        }

        for ancestor in ancestors {
            let Some(prefix) = slash_relative(&ancestor, &canon_root) else { continue };
            let gitignore = respect_gitignore.then(|| load_rules(&ancestor.join(".gitignore"))).flatten();
            let dot_ignore = respect_dot_ignore.then(|| load_rules(&ancestor.join(".ignore"))).flatten();
            if gitignore.is_some() || dot_ignore.is_some() {
                layer = Some(Rc::new(Self {
                    scope: LayerScope::Ancestor(prefix),
                    gitignore,
                    dot_ignore,
                    parent: layer,
                }));
            }
        }
        layer
    }

    /// Extends `parent` with any `.gitignore` / `.ignore` (and nested real `.git/info/exclude`)
    /// present in `absolute_dir`, anchored at `relative_dir` (`""` for workspace root).
    pub(crate) fn enter_dir(
        mut parent: Option<Rc<Self>>,
        relative_dir: &str,
        absolute_dir: &Path,
        respect_gitignore: bool,
        respect_dot_ignore: bool,
    ) -> Option<Rc<Self>> {
        if !respect_gitignore && !respect_dot_ignore {
            return parent;
        }
        if respect_gitignore
            && !relative_dir.is_empty()
            && let Some(nested_git_dir) = resolve_nested_git_dir(absolute_dir)
        {
            let info_dir = nested_git_dir.join("info");
            if !path_has_unsafe_link(&info_dir, 0)
                && let Some(exclude_rules) = load_rules(&info_dir.join("exclude"))
            {
                parent = Some(Rc::new(Self {
                    scope: LayerScope::Inside(relative_dir.to_owned()),
                    gitignore: Some(exclude_rules),
                    dot_ignore: None,
                    parent,
                }));
            }
        }
        let gitignore = respect_gitignore.then(|| load_rules(&absolute_dir.join(".gitignore"))).flatten();
        let dot_ignore = respect_dot_ignore.then(|| load_rules(&absolute_dir.join(".ignore"))).flatten();
        if gitignore.is_none() && dot_ignore.is_none() {
            return parent;
        }
        Some(Rc::new(Self {
            scope: LayerScope::Inside(relative_dir.to_owned()),
            gitignore,
            dot_ignore,
            parent,
        }))
    }

    fn check_kind(mut layer: Option<&Rc<Self>>, rel_from_root: &str, is_dir: bool, dot_ignore: bool) -> Decision {
        while let Some(node) = layer {
            let rules = if dot_ignore { node.dot_ignore.as_ref() } else { node.gitignore.as_ref() };
            if let Some(rules) = rules {
                let rel: Option<Cow<'_, str>> = match &node.scope {
                    LayerScope::Ancestor(prefix) => Some(Cow::Owned(format!("{prefix}/{rel_from_root}"))),
                    LayerScope::Inside(dir) if dir.is_empty() => Some(Cow::Borrowed(rel_from_root)),
                    LayerScope::Inside(dir) => {
                        rel_from_root.strip_prefix(dir).and_then(|rest| rest.strip_prefix('/')).map(Cow::Borrowed)
                    }
                };
                if let Some(rel) = rel {
                    let decision = rules.check(&rel, is_dir);
                    if decision != Decision::None {
                        return decision;
                    }
                }
            }
            layer = node.parent.as_ref();
        }
        Decision::None
    }

    /// Evaluates `rel_from_root` (slash-separated, non-empty). All `.ignore` layers (deepest to
    /// root) take precedence over all `.gitignore` / `.git/info/exclude` layers so ancestor
    /// `.ignore` negations and exclusions override nested `.gitignore` rules.
    pub(crate) fn check(layer: Option<&Rc<Self>>, rel_from_root: &str, is_dir: bool) -> Decision {
        let dot = Self::check_kind(layer, rel_from_root, is_dir, true);
        if dot != Decision::None {
            return dot;
        }
        Self::check_kind(layer, rel_from_root, is_dir, false)
    }

    /// Builds a matcher for a single directory listing at `key` (`"."` or `"a/b"`) under `root`.
    pub(crate) fn for_directory(
        root: &Path,
        key: &str,
        physical: &Path,
        respect_gitignore: bool,
        respect_dot_ignore: bool,
    ) -> DirectoryMatcher {
        if !respect_gitignore && !respect_dot_ignore {
            return DirectoryMatcher::Active(None);
        }
        let mut layer = Self::for_ancestors(root, respect_gitignore, respect_dot_ignore);
        let root_abs = if key == "." { physical } else { root };
        layer = Self::enter_dir(layer, "", root_abs, respect_gitignore, respect_dot_ignore);
        if key != "." {
            let segments: Vec<&str> = key.split('/').filter(|s| !s.is_empty()).collect();
            let mut acc = String::new();
            for (idx, seg) in segments.iter().enumerate() {
                if !acc.is_empty() {
                    acc.push('/');
                }
                acc.push_str(seg);
                if Self::check(layer.as_ref(), &acc, true) == Decision::Ignored {
                    return DirectoryMatcher::IgnoredAncestry;
                }
                let seg_abs = if idx + 1 == segments.len() { physical.to_path_buf() } else { root.join(&acc) };
                layer = Self::enter_dir(layer, &acc, &seg_abs, respect_gitignore, respect_dot_ignore);
            }
        }
        DirectoryMatcher::Active(layer)
    }
}

fn read_bounded_bytes(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = opts.open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    let mut buf = Vec::with_capacity(meta.len().min(65_536) as usize);
    file.take(max_bytes + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > max_bytes {
        return None;
    }
    Some(buf)
}

fn load_rules(path: &Path) -> Option<Arc<RuleSet>> {
    if !is_safe_git_pointer(&path.to_string_lossy(), path) {
        return None;
    }
    // Check existence without following symlinks first so directories without ignore files
    // exit in one syscall, and symlinked ignore files pointing to UNC/device paths are
    // rejected before `metadata`/`open` can probe them.
    fs::symlink_metadata(path).ok()?;
    if path_has_unsafe_link(path, 0) {
        return None;
    }
    let cache_key = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let meta = fs::metadata(&cache_key).ok()?;
    if !meta.is_file() || meta.len() > MAX_IGNORE_FILE_BYTES {
        return None;
    }
    let len = meta.len();
    let modified = meta.modified().ok();
    let trust_stat = modified
        .and_then(|m| SystemTime::now().duration_since(m).ok())
        .is_some_and(|age| age >= FRESH_MTIME_WINDOW);
    if trust_stat {
        let cache = RULE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get(&cache_key)
            && entry.len == len
            && entry.modified == modified
        {
            return entry.rules.clone();
        }
    }

    let bytes = read_bounded_bytes(&cache_key, MAX_IGNORE_FILE_BYTES)?;
    let digest: [u8; 32] = Sha256::digest(&bytes).into();
    {
        let mut cache = RULE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = cache.get_mut(&cache_key)
            && entry.digest == digest
        {
            entry.len = len;
            entry.modified = modified;
            return entry.rules.clone();
        }
    }

    let text = String::from_utf8_lossy(&bytes);
    let rules = RuleSet::parse(&text).map(Arc::new);
    {
        let mut cache = RULE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if cache.len() >= MAX_CACHE_ENTRIES {
            cache.clear();
        }
        cache.insert(cache_key, CachedRuleFile { len, modified, digest, rules: rules.clone() });
    }
    rules
}

#[cfg(windows)]
fn is_windows_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
    let numbered = |prefix: &str| {
        stem.strip_prefix(prefix)
            .is_some_and(|n| matches!(n, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"))
    };
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered("COM") || numbered("LPT")
}

fn is_safe_git_pointer(raw: &str, resolved: &Path) -> bool {
    if raw.contains('\0') {
        return false;
    }
    let is_verbatim_disk = raw.starts_with(r"\\?\")
        && raw.as_bytes().get(4).is_some_and(u8::is_ascii_alphabetic)
        && raw.as_bytes().get(5) == Some(&b':')
        && matches!(raw.as_bytes().get(6), Some(b'\\' | b'/'));
    // Reject UNC (`\\host`, `//host`), device (`\\.\`, `\\?\UNC\`, `\\?\GLOBALROOT\`) and raw NT
    // object-namespace paths (`\Device\...`, `\??\...`).
    if !is_verbatim_disk && (raw.starts_with('\\') || raw.starts_with("//")) {
        return false;
    }
    #[cfg(windows)]
    if !is_verbatim_disk && raw.starts_with('/') {
        return false;
    }
    for comp in resolved.components() {
        match comp {
            Component::Prefix(prefix) => match prefix.kind() {
                Prefix::UNC(..) | Prefix::VerbatimUNC(..) | Prefix::DeviceNS(..) | Prefix::Verbatim(..) => {
                    return false;
                }
                _ => {}
            },
            #[cfg(windows)]
            Component::Normal(seg) => {
                let name = seg.to_string_lossy();
                if name.contains(':') || is_windows_device_name(&name) {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}

fn is_link_entry(path: &Path) -> Option<bool> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        return Some(true);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x0400 != 0 && fs::read_link(path).is_ok() {
            return Some(true);
        }
    }
    Some(false)
}

/// Checks each path component without following unsafe links so a local symlink pointing to a
/// UNC share or device path is rejected before `metadata`/`open` can probe it.
fn path_has_unsafe_link(path: &Path, depth: u8) -> bool {
    if depth > 4 {
        return true;
    }
    let mut cur = PathBuf::new();
    for comp in path.components() {
        cur.push(comp);
        if matches!(comp, Component::Normal(_)) && is_link_entry(&cur) == Some(true) {
            let Ok(target) = fs::read_link(&cur) else {
                return true;
            };
            let raw = target.to_string_lossy();
            let resolved = if target.is_absolute() {
                target.clone()
            } else {
                cur.parent().map_or_else(|| target.clone(), |p| p.join(&target))
            };
            if !is_safe_git_pointer(&raw, &resolved) || path_has_unsafe_link(&resolved, depth + 1) {
                return true;
            }
        }
    }
    false
}

/// Only admits a real non-symlink `.git` directory for nested sub-repositories inside a workspace
/// so untrusted `.git` pointer files in subdirectories cannot redirect reads outside the host/root.
fn resolve_nested_git_dir(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if is_link_entry(&dot_git) != Some(false) {
        return None;
    }
    let meta = fs::symlink_metadata(&dot_git).ok()?;
    meta.is_dir().then_some(dot_git)
}

fn resolve_git_common_dir(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    if is_link_entry(&dot_git) != Some(false) {
        return None;
    }
    let meta = fs::symlink_metadata(&dot_git).ok()?;
    if meta.is_dir() {
        return Some(dot_git);
    }
    if !meta.is_file() {
        return None;
    }
    let bytes = read_bounded_bytes(&dot_git, MAX_GIT_POINTER_BYTES)?;
    let text = String::from_utf8_lossy(&bytes);
    let first = text.lines().next()?.trim();
    let raw_gitdir = first.strip_prefix("gitdir:")?.trim();
    if raw_gitdir.is_empty() {
        return None;
    }
    let gitdir = {
        let candidate = PathBuf::from(raw_gitdir);
        if candidate.is_absolute() { candidate } else { dir.join(candidate) }
    };
    if !is_safe_git_pointer(raw_gitdir, &gitdir)
        || path_has_unsafe_link(&gitdir, 0)
        || is_link_entry(&gitdir) != Some(false)
    {
        return None;
    }
    let commondir_file = gitdir.join("commondir");
    if is_link_entry(&commondir_file) == Some(false)
        && let Some(common_bytes) = read_bounded_bytes(&commondir_file, MAX_GIT_POINTER_BYTES)
    {
        let common_text = String::from_utf8_lossy(&common_bytes);
        let raw_common = common_text.lines().next().map(str::trim).unwrap_or_default();
        if !raw_common.is_empty() {
            let common = {
                let candidate = PathBuf::from(raw_common);
                if candidate.is_absolute() { candidate } else { gitdir.join(candidate) }
            };
            if !is_safe_git_pointer(raw_common, &common)
                || path_has_unsafe_link(&common, 0)
                || is_link_entry(&common) != Some(false)
            {
                return None;
            }
            return Some(common);
        }
    }
    Some(gitdir)
}

/// Stops at the first `.git` entry encountered so an unresolved `.git` pointer in a linked
/// worktree never crosses up into an enclosing parent repository's ignore rules.
fn find_enclosing_git_repo(start: &Path, resolve_common: bool) -> Option<(PathBuf, Option<PathBuf>)> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if fs::symlink_metadata(dir.join(".git")).is_ok() {
            let common = resolve_common.then(|| resolve_git_common_dir(dir)).flatten();
            return Some((dir.to_path_buf(), common));
        }
        cur = dir.parent();
    }
    None
}

fn slash_relative(base: &Path, child: &Path) -> Option<String> {
    let rel = child.strip_prefix(base).ok()?;
    let mut parts = Vec::new();
    for component in rel.components() {
        if let Component::Normal(seg) = component {
            parts.push(seg.to_str()?);
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

fn trim_trailing_unescaped_spaces(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b' ' {
        let mut backslashes = 0usize;
        let mut j = end - 1;
        while j > 0 && bytes[j - 1] == b'\\' {
            backslashes += 1;
            j -= 1;
        }
        if backslashes % 2 == 1 {
            break;
        }
        end -= 1;
    }
    &line[..end]
}

fn ends_with_unescaped_slash(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.last() != Some(&b'/') {
        return false;
    }
    let mut backslashes = 0usize;
    let mut j = bytes.len() - 1;
    while j > 0 && bytes[j - 1] == b'\\' {
        backslashes += 1;
        j -= 1;
    }
    backslashes % 2 == 0
}

struct ParsedRule {
    regex_source: String,
    anchored: bool,
    meta: RuleMeta,
}

fn parse_rule(raw: &str, order: u32) -> Option<ParsedRule> {
    let line = raw.strip_suffix('\r').unwrap_or(raw);
    let line = trim_trailing_unescaped_spaces(line);
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (negated, rest) = if let Some(stripped) = line.strip_prefix('!') { (true, stripped) } else { (false, line) };
    if rest.is_empty() {
        return None;
    }
    let (dir_only, rest) = if ends_with_unescaped_slash(rest) { (true, &rest[..rest.len() - 1]) } else { (false, rest) };
    if rest.is_empty() {
        return None;
    }
    let (anchored, pattern) = if let Some(stripped) = rest.strip_prefix('/') {
        (true, stripped)
    } else if rest.contains('/') {
        (true, rest)
    } else {
        (false, rest)
    };
    if pattern.is_empty() {
        return None;
    }
    Some(ParsedRule {
        regex_source: glob_to_regex(pattern),
        anchored,
        meta: RuleMeta { order, negated, dir_only },
    })
}

fn glob_to_regex(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(len * 2 + 4);
    out.push('^');
    let mut i = 0;
    while i < len {
        // Standalone `**` matches everything.
        if pattern == "**" {
            out.push_str(".*");
            break;
        }
        // Leading `**/` or `/**/` after a `/` matches zero or more directories.
        if (i == 0 || chars[i - 1] == '/')
            && i + 2 < len
            && chars[i] == '*'
            && chars[i + 1] == '*'
            && chars[i + 2] == '/'
        {
            out.push_str("(?:.+/)?");
            i += 3;
            continue;
        }
        // Trailing `/**` matches everything inside the directory, not the directory itself.
        if i + 3 == len && chars[i] == '/' && chars[i + 1] == '*' && chars[i + 2] == '*' {
            out.push_str("/.+");
            break;
        }
        match chars[i] {
            '*' => {
                out.push_str("[^/]*");
                i += 1;
            }
            '?' => {
                out.push_str("[^/]");
                i += 1;
            }
            '\\' => {
                if i + 1 < len {
                    push_escaped_char(&mut out, chars[i + 1]);
                    i += 2;
                } else {
                    out.push_str("\\\\");
                    i += 1;
                }
            }
            '[' => {
                if let Some((class_re, next_i)) = parse_char_class(&chars, i) {
                    out.push_str(&class_re);
                    i = next_i;
                } else {
                    out.push_str("\\[");
                    i += 1;
                }
            }
            c => {
                push_escaped_char(&mut out, c);
                i += 1;
            }
        }
    }
    out.push('$');
    out
}

fn parse_char_class(chars: &[char], start: usize) -> Option<(String, usize)> {
    let len = chars.len();
    let mut i = start + 1;
    if i >= len {
        return None;
    }
    let negated = matches!(chars[i], '!' | '^');
    if negated {
        i += 1;
    }
    let mut body = String::new();
    if negated {
        body.push('/');
    }
    let first_content = i;
    while i < len {
        if chars[i] == ']' && i > first_content {
            let class = if negated { format!("[^{body}]") } else { format!("[[{body}]&&[^/]]") };
            return Some((class, i + 1));
        }
        if chars[i] == '\\' && i + 1 < len {
            push_escaped_class_literal(&mut body, chars[i + 1]);
            i += 2;
        } else if chars[i] == '-' {
            let at_edge = i == first_content || (i + 1 < len && chars[i + 1] == ']');
            let doubled = (i > first_content && chars[i - 1] == '-') || (i + 1 < len && chars[i + 1] == '-');
            if at_edge || doubled {
                body.push_str("\\-");
            } else {
                body.push('-');
            }
            i += 1;
        } else {
            if chars[i] == '^' && body.is_empty() {
                body.push_str("\\^");
            } else {
                push_escaped_class_char(&mut body, chars[i]);
            }
            i += 1;
        }
    }
    None
}

fn push_escaped_char(out: &mut String, c: char) {
    if matches!(c, '\\' | '.' | '+' | '*' | '?' | '(' | ')' | '|' | '[' | ']' | '{' | '}' | '^' | '$') {
        out.push('\\');
    }
    out.push(c);
}

fn push_escaped_class_char(out: &mut String, c: char) {
    if matches!(c, '\\' | '[' | ']' | '&' | '~') {
        out.push('\\');
    }
    out.push(c);
}

fn push_escaped_class_literal(out: &mut String, c: char) {
    if matches!(c, '\\' | '[' | ']' | '-' | '^' | '&' | '~') {
        out.push('\\');
    }
    out.push(c);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comments_negations_directory_only_escapes_bom_and_globs() {
        let rules = RuleSet::parse(
            "\u{FEFF}# comment\n\
             generated/\r\n\
             *.log\n\
             !important.log\n\
             /root-only.txt\n\
             a/**/b.txt\n\
             inside/**\n\
             !inside/keep.txt\n\
             \\#literal-hash\n\
             \\!literal-bang\n\
             trail\\ \n\
             [!a-z].dat\n\
             [\\^x].car\n\
             [z\\-a].dash\n\
             [a--b].dbl\n\
             foo[.-0]bar\n",
        )
        .unwrap();

        assert_eq!(rules.check("generated", true), Decision::Ignored);
        assert_eq!(rules.check("sub/generated", true), Decision::Ignored);
        assert_eq!(rules.check("generated", false), Decision::None);
        assert_eq!(rules.check("app.log", false), Decision::Ignored);
        assert_eq!(rules.check("dir/important.log", false), Decision::Unignored);
        assert_eq!(rules.check("root-only.txt", false), Decision::Ignored);
        assert_eq!(rules.check("sub/root-only.txt", false), Decision::None);
        assert_eq!(rules.check("a/b.txt", false), Decision::Ignored);
        assert_eq!(rules.check("a/x/y/b.txt", false), Decision::Ignored);
        assert_eq!(rules.check("inside", true), Decision::None);
        assert_eq!(rules.check("inside/drop.txt", false), Decision::Ignored);
        assert_eq!(rules.check("inside/keep.txt", false), Decision::Unignored);
        assert_eq!(rules.check("#literal-hash", false), Decision::Ignored);
        assert_eq!(rules.check("!literal-bang", false), Decision::Ignored);
        assert_eq!(rules.check("trail ", false), Decision::Ignored);
        assert_eq!(rules.check("1.dat", false), Decision::Ignored);
        assert_eq!(rules.check("a.dat", false), Decision::None);
        assert_eq!(rules.check("^.car", false), Decision::Ignored);
        assert_eq!(rules.check("x.car", false), Decision::Ignored);
        assert_eq!(rules.check("y.car", false), Decision::None);
        assert_eq!(rules.check("-.dash", false), Decision::Ignored);
        assert_eq!(rules.check("z.dash", false), Decision::Ignored);
        assert_eq!(rules.check("m.dash", false), Decision::None);
        assert_eq!(rules.check("-.dbl", false), Decision::Ignored);
        assert_eq!(rules.check("a.dbl", false), Decision::Ignored);
        assert_eq!(rules.check("foo.bar", false), Decision::Ignored);
        assert_eq!(rules.check("foo0bar", false), Decision::Ignored);
        assert_eq!(rules.check("foo/bar", false), Decision::None);
    }

    #[test]
    fn dot_ignore_overrides_nested_gitignore_and_respects_directory_hierarchy() {
        let dir = crate::shared::test_dir("ignore-hierarchy");
        fs::create_dir_all(dir.join(".git").join("info")).unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join(".git").join("info").join("exclude"), "excluded-by-info.txt\n").unwrap();
        fs::write(dir.join(".gitignore"), "*.log\n.env\ngen/\n").unwrap();
        fs::write(dir.join(".ignore"), "!.env\n*.snap\ncustom-ignore/\n").unwrap();
        // Nested `.gitignore` tries to ignore `.env` and unignore `keep.snap`, and also unignores `sub.log`.
        fs::write(dir.join("sub").join(".gitignore"), ".env\n!keep.snap\n!sub.log\n").unwrap();

        let root_anc = IgnoreLayer::for_ancestors(&dir, true, true);
        let root_layer = IgnoreLayer::enter_dir(root_anc, "", &dir, true, true);
        let sub_layer = IgnoreLayer::enter_dir(root_layer.clone(), "sub", &dir.join("sub"), true, true);

        assert_eq!(IgnoreLayer::check(root_layer.as_ref(), "excluded-by-info.txt", false), Decision::Ignored);
        assert_eq!(IgnoreLayer::check(root_layer.as_ref(), ".env", false), Decision::Unignored);
        assert_eq!(IgnoreLayer::check(root_layer.as_ref(), "debug.log", false), Decision::Ignored);
        assert_eq!(IgnoreLayer::check(root_layer.as_ref(), "custom-ignore", true), Decision::Ignored);
        // Root `.ignore` overrides nested `sub/.gitignore` in both directions.
        assert_eq!(IgnoreLayer::check(sub_layer.as_ref(), "sub/.env", false), Decision::Unignored);
        assert_eq!(IgnoreLayer::check(sub_layer.as_ref(), "sub/keep.snap", false), Decision::Ignored);
        // Nested `sub/.gitignore` still overrides root `.gitignore`.
        assert_eq!(IgnoreLayer::check(sub_layer.as_ref(), "sub/sub.log", false), Decision::Unignored);
        assert_eq!(IgnoreLayer::check(sub_layer.as_ref(), "sub/other.log", false), Decision::Ignored);

        // Non-UTF-8 bytes in a comment line do not discard the rest of the ignore file.
        fs::write(dir.join("sub").join(".ignore"), b"# invalid \xFF\xFE comment\nbin-ignored.txt\n").unwrap();
        invalidate_path(&dir.join("sub").join(".ignore"));
        let sub_with_bin = IgnoreLayer::enter_dir(root_layer.clone(), "sub", &dir.join("sub"), true, true);
        assert_eq!(IgnoreLayer::check(sub_with_bin.as_ref(), "sub/bin-ignored.txt", false), Decision::Ignored);

        // With `.gitignore` disabled, only `.ignore` applies.
        let dot_only = IgnoreLayer::enter_dir(None, "", &dir, false, true);
        assert_eq!(IgnoreLayer::check(dot_only.as_ref(), "gen", true), Decision::None);
        assert_eq!(IgnoreLayer::check(dot_only.as_ref(), "custom-ignore", true), Decision::Ignored);

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_unc_and_device_gitdir_pointers_while_allowing_verbatim_local_disks() {
        assert!(!is_safe_git_pointer(r"\\attacker\share\repo", Path::new(r"\\attacker\share\repo")));
        assert!(!is_safe_git_pointer("//attacker/share/repo", Path::new("//attacker/share/repo")));
        assert!(!is_safe_git_pointer(r"\\.\pipe\evil", Path::new(r"\\.\pipe\evil")));
        assert!(!is_safe_git_pointer(r"\\?\UNC\attacker\share", Path::new(r"\\?\UNC\attacker\share")));
        assert!(!is_safe_git_pointer(r"\\?\GLOBALROOT\Device\Harddisk0", Path::new(r"\\?\GLOBALROOT\Device\Harddisk0")));
        assert!(!is_safe_git_pointer(r"\Device\Mup\attacker\share", Path::new(r"\Device\Mup\attacker\share")));
        assert!(!is_safe_git_pointer(r"\??\pipe\evil", Path::new(r"\??\pipe\evil")));
        #[cfg(windows)]
        {
            assert!(!is_safe_git_pointer("CON", Path::new("CON")));
            assert!(!is_safe_git_pointer("COM1.txt", Path::new("COM1.txt")));
            assert!(!is_safe_git_pointer(r"D:\repo\foo:stream", Path::new(r"D:\repo\foo:stream")));
        }
        assert!(is_safe_git_pointer(r"\\?\D:\CodeNomad\.git", Path::new(r"\\?\D:\CodeNomad\.git")));
        assert!(is_safe_git_pointer("../.git/worktrees/wt1", Path::new("/repo/.git/worktrees/wt1")));
    }
}
