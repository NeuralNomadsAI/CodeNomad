//! `.ignore` and `.gitignore` rule matching for workspace file search and workspace file listings.
mod git;
mod pattern;
#[cfg(test)]
mod tests;

use git::{find_enclosing_git_repo, is_safe_git_pointer, path_has_unsafe_link, resolve_nested_git_dir, slash_relative};
use pattern::RuleSet;
use sha2::{Digest, Sha256};
use std::{
    borrow::Cow,
    collections::HashMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, SystemTime},
};

const MAX_IGNORE_FILE_BYTES: u64 = 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 512;
const FRESH_MTIME_WINDOW: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    None,
    Ignored,
    Unignored,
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
        crate::fs_util::paths::canonicalize(path).ok()
    } else {
        None
    };
    let mut cache = RULE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    cache.remove(path);
    if let Some(canon) = canon {
        cache.remove(&canon);
    }
}

/// If `path` is a `.gitignore`, `.ignore`, or `<repo>/.git/info/exclude` file, returns the
/// directory whose subtree it governs and whether it affects `.gitignore` rules.
pub(crate) fn ignore_file_scope(path: &Path) -> Option<(&Path, bool)> {
    let name = path.file_name()?.to_str()?;
    if name.eq_ignore_ascii_case(".gitignore") {
        return Some((path.parent()?, true));
    }
    if name.eq_ignore_ascii_case(".ignore") {
        return Some((path.parent()?, false));
    }
    if name.eq_ignore_ascii_case("exclude") {
        let info_dir = path.parent()?;
        let git_dir = info_dir.parent()?;
        if info_dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case("info"))
            && git_dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(".git"))
        {
            return Some((git_dir.parent()?, true));
        }
    }
    None
}

enum LayerScope {
    /// Ignore file lives in an ancestor directory above the workspace root; `String` is the
    /// slash-separated relative path from that ancestor to the workspace root.
    Ancestor(String),
    /// Ignore file lives at the workspace root (`""`) or in a subdirectory below it.
    Inside(String),
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DirIgnoreHints {
    pub(crate) has_git: bool,
    pub(crate) has_gitignore: bool,
    pub(crate) has_dot_ignore: bool,
}

impl DirIgnoreHints {
    const ALL: Self = Self { has_git: true, has_gitignore: true, has_dot_ignore: true };

    pub(crate) fn observe(&mut self, name: &str) {
        if !name.starts_with('.') {
            return;
        }
        if name.eq_ignore_ascii_case(".git") {
            self.has_git = true;
        } else if name.eq_ignore_ascii_case(".gitignore") {
            self.has_gitignore = true;
        } else if name.eq_ignore_ascii_case(".ignore") {
            self.has_dot_ignore = true;
        }
    }
}

pub(crate) struct IgnoreLayer {
    scope: LayerScope,
    gitignore: Option<Arc<RuleSet>>,
    dot_ignore: Option<Arc<RuleSet>>,
    has_gitignore: bool,
    has_dot_ignore: bool,
    parent: Option<Rc<IgnoreLayer>>,
}

pub(crate) enum DirectoryMatcher {
    /// An ancestor directory strictly inside the workspace root is already ignored.
    IgnoredAncestry,
    Active(Option<Rc<IgnoreLayer>>),
}

impl IgnoreLayer {
    fn push(
        parent: Option<Rc<Self>>,
        scope: LayerScope,
        gitignore: Option<Arc<RuleSet>>,
        dot_ignore: Option<Arc<RuleSet>>,
    ) -> Rc<Self> {
        let has_gitignore = gitignore.is_some() || parent.as_ref().is_some_and(|p| p.has_gitignore);
        let has_dot_ignore = dot_ignore.is_some() || parent.as_ref().is_some_and(|p| p.has_dot_ignore);
        Rc::new(Self { scope, gitignore, dot_ignore, has_gitignore, has_dot_ignore, parent })
    }

    /// Loads repository-level exclusions (`.git/info/exclude`) and ancestor ignore files above
    /// `root` up to the enclosing Git repository root, if any.
    pub(crate) fn for_ancestors(root: &Path, respect_gitignore: bool, respect_dot_ignore: bool) -> Option<Rc<Self>> {
        if !respect_gitignore && !respect_dot_ignore {
            return None;
        }
        let canon_root = crate::fs_util::paths::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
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
                layer = Some(Self::push(layer, scope, Some(exclude_rules), None));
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
                layer = Some(Self::push(layer, LayerScope::Ancestor(prefix), gitignore, dot_ignore));
            }
        }
        layer
    }

    /// Extends `parent` with any `.gitignore` / `.ignore` (and nested real `.git/info/exclude`)
    /// present in `absolute_dir`, anchored at `relative_dir` (`""` for workspace root).
    pub(crate) fn enter_dir(
        parent: Option<Rc<Self>>,
        relative_dir: &str,
        absolute_dir: &Path,
        respect_gitignore: bool,
        respect_dot_ignore: bool,
    ) -> Option<Rc<Self>> {
        Self::enter_dir_hints(
            parent,
            relative_dir,
            absolute_dir,
            respect_gitignore,
            respect_dot_ignore,
            DirIgnoreHints::ALL,
        )
    }

    /// Same as `enter_dir`, skipping filesystem probes for entries already ruled out by `read_dir`.
    pub(crate) fn enter_dir_hints(
        mut parent: Option<Rc<Self>>,
        relative_dir: &str,
        absolute_dir: &Path,
        respect_gitignore: bool,
        respect_dot_ignore: bool,
        hints: DirIgnoreHints,
    ) -> Option<Rc<Self>> {
        let check_gitignore = respect_gitignore && hints.has_gitignore;
        let check_dot_ignore = respect_dot_ignore && hints.has_dot_ignore;
        let check_nested_git = respect_gitignore && !relative_dir.is_empty() && hints.has_git;
        if !check_gitignore && !check_dot_ignore && !check_nested_git {
            return parent;
        }
        if check_nested_git && let Some(nested_git_dir) = resolve_nested_git_dir(absolute_dir) {
            let info_dir = nested_git_dir.join("info");
            if !path_has_unsafe_link(&info_dir, 0)
                && let Some(exclude_rules) = load_rules(&info_dir.join("exclude"))
            {
                parent =
                    Some(Self::push(parent, LayerScope::Inside(relative_dir.to_owned()), Some(exclude_rules), None));
            }
        }
        let gitignore = check_gitignore.then(|| load_rules(&absolute_dir.join(".gitignore"))).flatten();
        let dot_ignore = check_dot_ignore.then(|| load_rules(&absolute_dir.join(".ignore"))).flatten();
        if gitignore.is_none() && dot_ignore.is_none() {
            return parent;
        }
        Some(Self::push(parent, LayerScope::Inside(relative_dir.to_owned()), gitignore, dot_ignore))
    }

    fn check_kind(mut layer: Option<&Rc<Self>>, rel_from_root: &str, is_dir: bool, dot_ignore: bool) -> Decision {
        while let Some(node) = layer {
            if (dot_ignore && !node.has_dot_ignore) || (!dot_ignore && !node.has_gitignore) {
                break;
            }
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
        let Some(top) = layer else { return Decision::None };
        if top.has_dot_ignore {
            let dot = Self::check_kind(layer, rel_from_root, is_dir, true);
            if dot != Decision::None {
                return dot;
            }
        }
        if top.has_gitignore {
            return Self::check_kind(layer, rel_from_root, is_dir, false);
        }
        Decision::None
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

pub(super) fn read_bounded_bytes(path: &Path, max_bytes: u64) -> Option<Vec<u8>> {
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
    let cache_key = crate::fs_util::paths::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let meta = fs::metadata(&cache_key).ok()?;
    if !meta.is_file() || meta.len() > MAX_IGNORE_FILE_BYTES {
        return None;
    }
    let len = meta.len();
    let modified = meta.modified().ok();
    let trust_stat =
        modified.and_then(|m| SystemTime::now().duration_since(m).ok()).is_some_and(|age| age >= FRESH_MTIME_WINDOW);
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
