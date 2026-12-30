use super::Decision;
use regex::{RegexBuilder, RegexSet, RegexSetBuilder};

const MAX_RULES_PER_FILE: usize = 4_000;
const REGEX_SET_SIZE_LIMIT: usize = 4 * 1024 * 1024;
const MAX_SINGLE_RULE_SIZE_LIMIT: usize = 256 * 1024;

#[derive(Clone, Copy)]
struct RuleMeta {
    order: u32,
    negated: bool,
    dir_only: bool,
}

struct CompiledBucket {
    set: RegexSet,
    meta: Vec<RuleMeta>,
    max_order: u32,
}

impl CompiledBucket {
    fn build_slice(patterns: &[(String, RuleMeta)]) -> Result<Self, regex::Error> {
        let sources: Vec<&str> = patterns.iter().map(|(s, _)| s.as_str()).collect();
        let set = RegexSetBuilder::new(&sources)
            .case_insensitive(cfg!(windows))
            .size_limit(REGEX_SET_SIZE_LIMIT)
            .dfa_size_limit(REGEX_SET_SIZE_LIMIT)
            .build()?;
        let meta: Vec<RuleMeta> = patterns.iter().map(|(_, m)| *m).collect();
        let max_order = meta.iter().map(|m| m.order).max().unwrap_or(0);
        Ok(Self { set, meta, max_order })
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
        if !self.set.is_match(target) {
            return None;
        }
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

pub(super) struct RuleSet {
    anchored: Option<CompiledBucket>,
    basename: Option<CompiledBucket>,
}

impl RuleSet {
    pub(super) fn parse(content: &str) -> Option<Self> {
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

    pub(super) fn check(&self, rel: &str, is_dir: bool) -> Decision {
        let basename = self.basename.as_ref().and_then(|b| {
            let name = rel.rsplit('/').next().unwrap_or(rel);
            b.best_match(name, is_dir)
        });
        let anchored = self.anchored.as_ref().and_then(|a| {
            if basename.is_some_and(|b| b.order >= a.max_order) {
                return None;
            }
            a.best_match(rel, is_dir)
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
    let (dir_only, rest) =
        if ends_with_unescaped_slash(rest) { (true, &rest[..rest.len() - 1]) } else { (false, rest) };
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
    Some(ParsedRule { regex_source: glob_to_regex(pattern), anchored, meta: RuleMeta { order, negated, dir_only } })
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
