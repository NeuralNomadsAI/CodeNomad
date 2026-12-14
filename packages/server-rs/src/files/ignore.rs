//! `.ignore` and `.gitignore` rule matching for workspace file search and workspace file listings.
use regex::{Regex, RegexBuilder};
use std::{
    borrow::Cow,
    fs,
    io::Read,
    path::{Path, PathBuf},
    rc::Rc,
};

const MAX_IGNORE_FILE_BYTES: u64 = 1024 * 1024;
const MAX_RULES_PER_FILE: usize = 10_000;
const MAX_GIT_POINTER_BYTES: u64 = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Decision {
    None,
    Ignored,
    Unignored,
}

struct Rule {
    regex: Regex,
    negated: bool,
    dir_only: bool,
    anchored: bool,
}

impl Rule {
    fn matches(&self, rel: &str, is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        let target = if self.anchored { rel } else { rel.rsplit('/').next().unwrap_or(rel) };
        self.regex.is_match(target)
    }
}

struct RuleSet {
    rules: Vec<Rule>,
}

impl RuleSet {
    fn parse(content: &str) -> Option<Self> {
        let mut rules = Vec::new();
        for raw in content.split('\n') {
            if rules.len() >= MAX_RULES_PER_FILE {
                break;
            }
            if let Some(rule) = parse_rule(raw) {
                rules.push(rule);
            }
        }
        (!rules.is_empty()).then_some(Self { rules })
    }

    fn check(&self, rel: &str, is_dir: bool) -> Decision {
        for rule in self.rules.iter().rev() {
            if rule.matches(rel, is_dir) {
                return if rule.negated { Decision::Unignored } else { Decision::Ignored };
            }
        }
        Decision::None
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
    gitignore: Option<RuleSet>,
    dot_ignore: Option<RuleSet>,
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
        let (repo_root, common_git_dir) = find_enclosing_git_repo(&canon_root)?;
        let mut layer: Option<Rc<Self>> = None;

        if respect_gitignore
            && let Some(exclude_rules) = load_rules(&common_git_dir.join("info").join("exclude"))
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

    /// Extends `parent` with any `.gitignore` / `.ignore` (and nested `.git/info/exclude`) present
    /// in `absolute_dir`, anchored at `relative_dir` (`""` for workspace root).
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
            && let Some(common_git_dir) = resolve_git_common_dir(absolute_dir)
            && let Some(exclude_rules) = load_rules(&common_git_dir.join("info").join("exclude"))
        {
            parent = Some(Rc::new(Self {
                scope: LayerScope::Inside(relative_dir.to_owned()),
                gitignore: Some(exclude_rules),
                dot_ignore: None,
                parent,
            }));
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

    /// Evaluates `rel_from_root` (slash-separated, non-empty) from deepest layer to root,
    /// giving `.ignore` precedence over `.gitignore` in the same directory.
    pub(crate) fn check(mut layer: Option<&Rc<Self>>, rel_from_root: &str, is_dir: bool) -> Decision {
        while let Some(node) = layer {
            let rel: Option<Cow<'_, str>> = match &node.scope {
                LayerScope::Ancestor(prefix) => Some(Cow::Owned(format!("{prefix}/{rel_from_root}"))),
                LayerScope::Inside(dir) if dir.is_empty() => Some(Cow::Borrowed(rel_from_root)),
                LayerScope::Inside(dir) => {
                    rel_from_root.strip_prefix(dir).and_then(|rest| rest.strip_prefix('/')).map(Cow::Borrowed)
                }
            };
            if let Some(rel) = rel {
                if let Some(rules) = &node.dot_ignore {
                    let decision = rules.check(&rel, is_dir);
                    if decision != Decision::None {
                        return decision;
                    }
                }
                if let Some(rules) = &node.gitignore {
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

fn read_bounded_text(path: &Path, max_bytes: u64) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max_bytes {
        return None;
    }
    let mut file = fs::File::open(path).ok()?;
    let mut buf = Vec::with_capacity(meta.len().min(65_536) as usize);
    file.take(max_bytes + 1).read_to_end(&mut buf).ok()?;
    if buf.len() as u64 > max_bytes {
        return None;
    }
    String::from_utf8(buf).ok()
}

fn load_rules(path: &Path) -> Option<RuleSet> {
    let text = read_bounded_text(path, MAX_IGNORE_FILE_BYTES)?;
    RuleSet::parse(&text)
}

fn resolve_git_common_dir(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    let meta = fs::metadata(&dot_git).ok()?;
    if meta.is_dir() {
        return Some(dot_git);
    }
    if !meta.is_file() {
        return None;
    }
    let text = read_bounded_text(&dot_git, MAX_GIT_POINTER_BYTES)?;
    let first = text.lines().next()?.trim();
    let raw_gitdir = first.strip_prefix("gitdir:")?.trim();
    if raw_gitdir.is_empty() {
        return None;
    }
    let gitdir = {
        let candidate = PathBuf::from(raw_gitdir);
        if candidate.is_absolute() { candidate } else { dir.join(candidate) }
    };
    if let Some(common_text) = read_bounded_text(&gitdir.join("commondir"), MAX_GIT_POINTER_BYTES) {
        let raw_common = common_text.lines().next().map(str::trim).unwrap_or_default();
        if !raw_common.is_empty() {
            let common = PathBuf::from(raw_common);
            return Some(if common.is_absolute() { common } else { gitdir.join(common) });
        }
    }
    Some(gitdir)
}

fn find_enclosing_git_repo(start: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut cur = Some(start);
    while let Some(dir) = cur {
        if let Some(common) = resolve_git_common_dir(dir) {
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
        if let std::path::Component::Normal(seg) = component {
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

fn parse_rule(raw: &str) -> Option<Rule> {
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
    let source = glob_to_regex(pattern);
    let regex = RegexBuilder::new(&source).case_insensitive(cfg!(windows)).size_limit(1 << 20).build().ok()?;
    Some(Rule { regex, negated, dir_only, anchored })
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
            let mut class = String::with_capacity(body.len() + 3);
            class.push('[');
            if negated {
                class.push('^');
            }
            class.push_str(&body);
            class.push(']');
            return Some((class, i + 1));
        }
        if chars[i] == '\\' && i + 1 < len {
            push_escaped_class_char(&mut body, chars[i + 1]);
            i += 2;
        } else {
            push_escaped_class_char(&mut body, chars[i]);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comments_negations_directory_only_escapes_and_globs() {
        let rules = RuleSet::parse(
            "# comment\n\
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
             [!a-z].dat\n",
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
    }

    #[test]
    fn dot_ignore_overrides_gitignore_and_respects_directory_hierarchy() {
        let dir = crate::shared::test_dir("ignore-hierarchy");
        fs::create_dir_all(dir.join(".git").join("info")).unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join(".git").join("info").join("exclude"), "excluded-by-info.txt\n").unwrap();
        fs::write(dir.join(".gitignore"), "*.log\n.env\ngen/\n").unwrap();
        fs::write(dir.join(".ignore"), "!.env\ncustom-ignore/\n").unwrap();
        fs::write(dir.join("sub").join(".gitignore"), "!sub.log\n").unwrap();

        let root_anc = IgnoreLayer::for_ancestors(&dir, true, true);
        let root_layer = IgnoreLayer::enter_dir(root_anc, "", &dir, true, true);
        let sub_layer = IgnoreLayer::enter_dir(root_layer.clone(), "sub", &dir.join("sub"), true, true);

        assert_eq!(IgnoreLayer::check(root_layer.as_ref(), "excluded-by-info.txt", false), Decision::Ignored);
        assert_eq!(IgnoreLayer::check(root_layer.as_ref(), ".env", false), Decision::Unignored);
        assert_eq!(IgnoreLayer::check(root_layer.as_ref(), "debug.log", false), Decision::Ignored);
        assert_eq!(IgnoreLayer::check(root_layer.as_ref(), "custom-ignore", true), Decision::Ignored);
        assert_eq!(IgnoreLayer::check(sub_layer.as_ref(), "sub/sub.log", false), Decision::Unignored);
        assert_eq!(IgnoreLayer::check(sub_layer.as_ref(), "sub/other.log", false), Decision::Ignored);

        // With `.gitignore` disabled, only `.ignore` applies.
        let dot_only = IgnoreLayer::enter_dir(None, "", &dir, false, true);
        assert_eq!(IgnoreLayer::check(dot_only.as_ref(), "gen", true), Decision::None);
        assert_eq!(IgnoreLayer::check(dot_only.as_ref(), "custom-ignore", true), Decision::Ignored);

        let _ = fs::remove_dir_all(dir);
    }
}
