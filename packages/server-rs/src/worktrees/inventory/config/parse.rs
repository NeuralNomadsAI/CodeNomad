//! Strict fail-closed parser for Git config files referenced by `includeIf.*.path`.

/// Inspect a Git config file referenced by `includeIf.*.path`.
/// Returns `true` only when the entire file parses cleanly and contains no topology-affecting
/// keys (`core.worktree`, non-false `core.bare`, `core.repositoryformatversion`), no
/// `[extensions]` section, and no nested `[include]` / `[includeIf]` sections. Any unrecognized
/// syntax, non-UTF-8 content, or ambiguous escape fails closed (`false`).
pub(super) fn include_if_file_is_topology_safe(bytes: &[u8]) -> bool {
    topology_safe(bytes, false)
}

/// The same for a repository's own `config`, where `repositoryformatversion` and
/// `[extensions]` are ordinary.
pub(super) fn repository_file_is_topology_safe(bytes: &[u8]) -> bool {
    topology_safe(bytes, true)
}

fn topology_safe(bytes: &[u8], repository: bool) -> bool {
    if bytes.contains(&0)
        || bytes.iter().enumerate().any(|(idx, &ch)| ch == b'\r' && bytes.get(idx + 1) != Some(&b'\n'))
    {
        return false;
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let b = text.as_bytes();
    let len = b.len();
    let mut i = 0usize;
    let mut current_section: Option<(String, bool)> = None;

    while i < len {
        while i < len && matches!(b[i], b' ' | b'\t' | b'\r' | b'\n') {
            i += 1;
        }
        if i >= len {
            break;
        }
        if matches!(b[i], b'#' | b';') {
            while i < len && b[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b[i] == b'[' {
            let Some((section, has_subsection)) = parse_section_header(text, b, &mut i) else {
                return false;
            };
            if matches!(section.as_str(), "include" | "includeif") || (!repository && section == "extensions") {
                return false;
            }
            current_section = Some((section, has_subsection));
            continue;
        }

        let Some((ref section, has_subsection)) = current_section else {
            return false;
        };
        if !b[i].is_ascii_alphabetic() {
            return false;
        }
        let key_start = i;
        i += 1;
        while i < len && (b[i].is_ascii_alphanumeric() || b[i] == b'-') {
            i += 1;
        }
        let key = text[key_start..i].to_ascii_lowercase();
        while i < len && matches!(b[i], b' ' | b'\t') {
            i += 1;
        }
        let value = if i >= len || matches!(b[i], b'\n' | b'\r') {
            None
        } else if matches!(b[i], b'#' | b';') {
            while i < len && b[i] != b'\n' {
                i += 1;
            }
            None
        } else if b[i] == b'=' {
            i += 1;
            let Some(parsed) = parse_config_value(b, &mut i) else {
                return false;
            };
            Some(parsed)
        } else {
            return false;
        };

        if section == "core" && !has_subsection {
            if key == "worktree" || (!repository && key == "repositoryformatversion") {
                return false;
            }
            if key == "bare" && !value.as_deref().is_some_and(|v| v.eq_ignore_ascii_case("false")) {
                return false;
            }
        }
    }
    true
}

fn parse_section_header(text: &str, b: &[u8], i: &mut usize) -> Option<(String, bool)> {
    let len = b.len();
    *i += 1;
    let start = *i;
    while *i < len && (b[*i].is_ascii_alphanumeric() || b[*i] == b'-') {
        *i += 1;
    }
    if *i == start || *i >= len {
        return None;
    }
    let section = text[start..*i].to_ascii_lowercase();
    if b[*i] == b']' {
        *i += 1;
        return Some((section, false));
    }
    if b[*i] == b'.' {
        *i += 1;
        let sub_start = *i;
        while *i < len && (b[*i].is_ascii_alphanumeric() || matches!(b[*i], b'-' | b'.')) {
            *i += 1;
        }
        if *i == sub_start || *i >= len || b[*i] != b']' {
            return None;
        }
        *i += 1;
        return Some((section, true));
    }
    if !matches!(b[*i], b' ' | b'\t') {
        return None;
    }
    while *i < len && matches!(b[*i], b' ' | b'\t') {
        *i += 1;
    }
    if *i >= len || b[*i] != b'"' {
        return None;
    }
    *i += 1;
    loop {
        if *i >= len || matches!(b[*i], b'\n' | b'\r') {
            return None;
        }
        if b[*i] == b'\\' {
            *i += 1;
            if *i >= len || matches!(b[*i], b'\n' | b'\r') {
                return None;
            }
            *i += 1;
        } else if b[*i] == b'"' {
            *i += 1;
            break;
        } else {
            *i += 1;
        }
    }
    if *i >= len || b[*i] != b']' {
        return None;
    }
    *i += 1;
    Some((section, true))
}

fn parse_config_escape(b: &[u8], i: &mut usize, out: &mut Vec<u8>, trailing_ws: &mut usize) -> bool {
    let len = b.len();
    *i += 1;
    if *i >= len {
        return false;
    }
    let escaped = match b[*i] {
        b'\n' => {
            *trailing_ws = 0;
            *i += 1;
            return true;
        }
        b'\r' if *i + 1 < len && b[*i + 1] == b'\n' => {
            *trailing_ws = 0;
            *i += 2;
            return true;
        }
        b'\\' => b'\\',
        b'"' => b'"',
        b'n' => b'\n',
        b't' => b'\t',
        b'b' => 0x08,
        _ => return false,
    };
    out.push(escaped);
    *trailing_ws = 0;
    *i += 1;
    true
}

fn parse_config_value(b: &[u8], i: &mut usize) -> Option<String> {
    let len = b.len();
    let mut out = Vec::new();
    let mut in_quotes = false;
    let mut trailing_ws = 0usize;

    while *i < len {
        let ch = b[*i];
        if in_quotes {
            match ch {
                b'"' => {
                    in_quotes = false;
                    *i += 1;
                }
                b'\\' => {
                    if !parse_config_escape(b, i, &mut out, &mut trailing_ws) {
                        return None;
                    }
                }
                b'\n' | b'\r' => return None,
                _ => {
                    out.push(ch);
                    trailing_ws = 0;
                    *i += 1;
                }
            }
        } else {
            match ch {
                b'"' => {
                    in_quotes = true;
                    trailing_ws = 0;
                    *i += 1;
                }
                b'#' | b';' => {
                    while *i < len && b[*i] != b'\n' {
                        *i += 1;
                    }
                    break;
                }
                b'\n' => {
                    *i += 1;
                    break;
                }
                b'\r' => {
                    *i += 1;
                    if *i >= len || b[*i] != b'\n' {
                        return None;
                    }
                    *i += 1;
                    break;
                }
                b'\\' => {
                    if !parse_config_escape(b, i, &mut out, &mut trailing_ws) {
                        return None;
                    }
                }
                b' ' | b'\t' => {
                    if !out.is_empty() {
                        out.push(ch);
                        trailing_ws += 1;
                    }
                    *i += 1;
                }
                _ => {
                    out.push(ch);
                    trailing_ws = 0;
                    *i += 1;
                }
            }
        }
    }
    if in_quotes {
        return None;
    }
    if trailing_ws > 0 {
        out.truncate(out.len().saturating_sub(trailing_ws));
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::{include_if_file_is_topology_safe, repository_file_is_topology_safe};

    #[test]
    fn include_if_parser_accepts_typical_user_profiles_and_rejects_topology_or_ambiguity() {
        assert!(include_if_file_is_topology_safe(
            b"\xEF\xBB\xBF# Work profile\n[user]\n\tname = Jane Doe\n\temail = jane@corp.example\n\tsigningkey = \"KEY \\\"1\\\"\"\n[core]\n\tsshCommand = ssh -i ~/.ssh/id_work\n\tbare = false\n[url \"git@corp.example:\"]\n\tinsteadOf = https://corp.example/\n[commit]\n\tgpgsign\n"
        ));
        assert!(include_if_file_is_topology_safe(
            b"[user] email = a@b ; inline comment\n[core]\n\teditor = code \\\n\t--wait\n"
        ));
        assert!(!include_if_file_is_topology_safe(b"[core]\n\tworktree = /elsewhere\n"));
        assert!(!include_if_file_is_topology_safe(b"[core] worktree = /elsewhere\n"));
        assert!(!include_if_file_is_topology_safe(b"[CORE]\n\tWorkTree = /elsewhere\n"));
        assert!(!include_if_file_is_topology_safe(b"[core]\n\tbare = true\n"));
        assert!(!include_if_file_is_topology_safe(b"[core]\n\tbare\n"));
        assert!(!include_if_file_is_topology_safe(b"[core]\n\tbare = false   \"\"\n"));
        assert!(!include_if_file_is_topology_safe(b"[core]\n\tbare = false   \\\n\n"));
        assert!(!include_if_file_is_topology_safe(b"[core]\r\n\tbare = false   \\\r\n\r\n"));
        assert!(!include_if_file_is_topology_safe(b"[user \"a\"   ]\n\tname = x\n"));
        assert!(!include_if_file_is_topology_safe(b"[user.foo bar]\n\tname = x\n"));
        assert!(!include_if_file_is_topology_safe(b"[user.foo_bar]\n\tname = x\n"));
        assert!(!include_if_file_is_topology_safe(b"[user.foo/bar]\n\tname = x\n"));
        assert!(include_if_file_is_topology_safe(b"[user.foo-bar.baz]\n\tname = x\n"));
        assert!(!include_if_file_is_topology_safe(b"[user]\r\tname = bare-cr\n"));
        assert!(!include_if_file_is_topology_safe(b"[core]\n\tbare = false\rworktree = /elsewhere\n"));
        assert!(!include_if_file_is_topology_safe(b"[user]\n\tname = a\0b\n"));
        assert!(include_if_file_is_topology_safe(b"[core]\r\n\tbare = false\r\n"));
        assert!(!include_if_file_is_topology_safe(b"[core]\n\trepositoryformatversion = 1\n"));
        assert!(!include_if_file_is_topology_safe(b"[extensions]\n\tworktreeConfig = true\n"));
        assert!(!include_if_file_is_topology_safe(b"[include]\n\tpath = nested.gitconfig\n"));
        assert!(!include_if_file_is_topology_safe(b"[includeIf \"gitdir:x/\"]\n\tpath = nested.gitconfig\n"));
        assert!(!include_if_file_is_topology_safe(b"[user]\n\tname = \"unclosed\n"));
        assert!(!include_if_file_is_topology_safe(b"orphan = value\n"));
        assert!(!include_if_file_is_topology_safe(b"[user]\n\tbad = \\x\n"));
        assert!(!include_if_file_is_topology_safe(&[0xff, 0xfe]));
    }

    #[test]
    fn repository_config_accepts_ordinary_layouts_and_rejects_a_moved_worktree() {
        assert!(repository_file_is_topology_safe(
            b"[core]\n\trepositoryformatversion = 1\n\tbare = false\n[extensions]\n\tworktreeConfig = true\n\
              [branch \"fix/worktree\"]\n\tmerge = refs/heads/fix/worktree\n"
        ));
        assert!(!repository_file_is_topology_safe(b"[core]\n\tworktree = /elsewhere\n"));
        assert!(!repository_file_is_topology_safe(b"[include]\n\tpath = nested.gitconfig\n"));
    }
}
