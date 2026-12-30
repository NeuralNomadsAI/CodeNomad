//! `memory/project-identity.ts` with `forge/remote.ts` `parseRepositoryRemoteUrl`:
//! SHA-256 of `remote:<host/path>` (origin, else the first sorted remote) or of
//! `local:<physical shared repository root or folder>`. Host paths only: this backend
//! refuses WSL locations before they reach here.

use super::model::{Code, Result, fail};
use crate::shared::js_trim;
use sha2::{Digest, Sha256};
use std::{borrow::Cow, path::Path, time::Duration};

fn identity(source: &str, value: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(source.as_bytes());
    hasher.update(b":");
    hasher.update(value.as_bytes());
    format!("{:x}", hasher.finalize())
}

fn encode_component_into(out: &mut String, value: &str) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0xf) as usize] as char);
        }
    }
}

/// JS `encodeURIComponent`.
pub(crate) fn encode_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    encode_component_into(&mut out, value);
    out
}

fn has_scheme(s: &str) -> bool {
    s.split_once("://").is_some_and(|(scheme, _)| {
        scheme.eq_ignore_ascii_case("http")
            || scheme.eq_ignore_ascii_case("https")
            || scheme.eq_ignore_ascii_case("ssh")
            || scheme.eq_ignore_ascii_case("git")
    })
}

fn parse_port(authority: &str) -> &str {
    let Some((_, p)) = authority.rsplit_once(':') else { return "" };
    if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
        return "";
    }
    let stripped = p.trim_start_matches('0');
    if stripped.is_empty() { "0" } else { stripped }
}

fn parse_scp(trimmed: &str) -> Option<(&str, &str)> {
    let is_sep = |c: char| c == '/' || crate::shared::js_space(c);
    let is_eol = |c: char| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    let match_tail = |rest: &str| {
        let (host, path) = rest.split_once(':')?;
        if host.is_empty()
            || host.chars().any(is_sep)
            || path.is_empty()
            || path.starts_with('/')
            || path.chars().any(is_eol)
        {
            return None;
        }
        Some((host, path))
    };
    if let Some((user, rest)) = trimmed.split_once('@')
        && !user.is_empty()
        && !user.chars().any(|c| c == '/' || crate::shared::js_space(c))
        && let Some(matched) = match_tail(rest)
    {
        return Some(matched);
    }
    match_tail(trimmed)
}

fn valid_hostname(host: &str) -> bool {
    let alnum = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
    !host.is_empty()
        && host.split('.').all(|label| {
            let b = label.as_bytes();
            !b.is_empty() && alnum(b[0]) && alnum(b[b.len() - 1]) && b.iter().all(|&c| alnum(c) || c == b'-')
        })
}

/// `parseRepositoryRemoteUrl(url)` → `host/path`.
pub fn normalize_remote(url: &str) -> Option<String> {
    let trimmed = js_trim(url);
    let (host, port, raw): (String, &str, Cow<'_, str>) = if has_scheme(trimmed) {
        let parsed = reqwest::Url::parse(trimmed).ok()?;
        let host = parsed.host_str()?.to_lowercase();
        // `URL.port` drops default ports; identity keeps the written authority.
        let authority = trimmed.split('/').nth(2).unwrap_or_default();
        let authority = authority.rsplit('@').next().unwrap_or_default();
        let port = parse_port(authority);
        (host, port, Cow::Owned(parsed.path().to_owned()))
    } else if let Some((host, path)) = parse_scp(trimmed) {
        if host.len() == 1 && host.as_bytes()[0].is_ascii_alphabetic() {
            return None;
        }
        (host.to_lowercase(), "", Cow::Borrowed(path))
    } else {
        return None;
    };
    let bracket = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    let valid_host = match bracket {
        Some(inner) => inner.parse::<std::net::Ipv6Addr>().is_ok(),
        None => valid_hostname(&host),
    };
    if host.is_empty()
        || !valid_host
        || (!port.is_empty() && !(port.len() <= 5 && port.bytes().all(|b| b.is_ascii_digit())))
        || raw.is_empty()
    {
        return None;
    }
    let mut out = String::with_capacity(host.len() + port.len() + raw.len() + 2);
    out.push_str(&host);
    if !port.is_empty() {
        out.push(':');
        out.push_str(port);
    }
    let mut parts = raw.trim_matches('/').split('/').peekable();
    while let Some(part) = parts.next() {
        let mut decoded = crate::shared::decode_component(part)?;
        if parts.peek().is_none()
            && decoded.len() >= 4
            && decoded.is_char_boundary(decoded.len() - 4)
            && decoded[decoded.len() - 4..].eq_ignore_ascii_case(".git")
        {
            decoded.truncate(decoded.len() - 4);
        }
        if decoded.is_empty()
            || decoded.bytes().all(|b| b == b'.')
            || decoded.bytes().any(|b| b <= 0x1f || b == 0x7f || b == b'/' || b == b'\\')
        {
            return None;
        }
        out.push('/');
        encode_component_into(&mut out, &decoded);
    }
    Some(out)
}

enum GitRead {
    Ok(String),
    NotRepository,
    Failed,
}

fn is_not_repo(stderr: &str) -> bool {
    stderr.split('\n').any(|line| {
        line.strip_prefix("fatal: not a git repository (or any ").is_some_and(|rest| {
            rest.starts_with("of the parent directories") || rest.starts_with("parent up to mount point")
        })
    })
}

async fn git(directory: &Path, args: &[&str]) -> Result<GitRead> {
    let directory = crate::bench::checked_fixture_path(directory)
        .map_err(|_| fail(Code::Unreadable, "Cannot resolve memory project"))?;
    let mut cmd = crate::bench::command("git");
    cmd.arg("-C").arg(directory.as_ref()).args(args);
    super::git::clean(&mut cmd);
    cmd.env("LC_ALL", "C").env("LANGUAGE", "C");
    match super::git::execute(cmd, Duration::from_secs(10)).await {
        // `runWorktreeGit` drops one trailing line break.
        Ok(v) => {
            Ok(GitRead::Ok(v.strip_suffix('\n').map(|s| s.strip_suffix('\r').unwrap_or(s)).unwrap_or(&v).to_owned()))
        }
        Err(super::git::GitError::Missing) => Err(fail(Code::GitUnavailable, "Memory project Git is unavailable")),
        Err(super::git::GitError::Exit(128, stderr)) if is_not_repo(&stderr) => Ok(GitRead::NotRepository),
        Err(_) => Ok(GitRead::Failed),
    }
}

fn local(value: &Path, anchor: Option<&Path>) -> Result<String> {
    let resolved = crate::bench::checked_fixture_path(value)
        .and_then(crate::fs_util::paths::canonicalize)
        .map_err(|_| fail(Code::Unreadable, "Cannot resolve memory project"))?;
    if anchor.is_some_and(|a| !crate::fs_util::paths::admits_canonical(Path::new(""), a, &resolved)) {
        return Err(fail(Code::Unreadable, "Invalid memory repository path"));
    }
    let text = resolved.to_string_lossy().into_owned();
    if !resolved.is_absolute() || text.bytes().any(|b| b <= 0x1f || b == 0x7f) {
        return Err(fail(Code::Unreadable, "Invalid memory project path"));
    }
    Ok(identity("local", &if cfg!(windows) { text.to_lowercase() } else { text }))
}

/// `resolveMemoryProjectIdentity({ directory })` → the namespace hash.
pub async fn resolve(directory: &str) -> Result<String> {
    if directory.is_empty() || directory.bytes().any(|b| b <= 0x1f || b == 0x7f) || !Path::new(directory).is_absolute()
    {
        return Err(fail(Code::Invalid, "Invalid memory project directory"));
    }
    let dir = Path::new(directory);
    let unreadable = || fail(Code::Unreadable, "Cannot resolve memory project");
    let common = match git(dir, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await? {
        GitRead::Ok(v) => crate::fs_util::paths::normalize_git_output(&v).into_owned(),
        GitRead::NotRepository => return local(dir, None),
        GitRead::Failed => return Err(unreadable()),
    };
    if !Path::new(&common).is_absolute()
        || common.bytes().any(|b| b <= 0x1f || b == 0x7f)
        || !crate::fs_util::paths::admits_for(Path::new(""), dir, &common)
    {
        return Err(fail(Code::Unreadable, "Invalid memory repository path"));
    }
    let common_path = Path::new(&common);
    crate::bench::checked_fixture_path(common_path).map_err(|_| unreadable())?;
    let GitRead::Ok(listed) = git(dir, &["remote"]).await? else { return Err(unreadable()) };
    let mut names: Vec<&str> =
        listed.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).filter(|l| !l.is_empty()).collect();
    names.sort_by(|a, b| super::rules::js_cmp(a, b));
    let name = if names.contains(&"origin") { Some("origin") } else { names.first().copied() };
    if let Some(name) = name {
        let GitRead::Ok(url) = git(dir, &["remote", "get-url", "--", name]).await? else { return Err(unreadable()) };
        if let Some(normalized) = normalize_remote(&url) {
            return Ok(identity("remote", &normalized));
        }
    }
    // The shared repository, whichever linked checkout is active.
    let base = common.rsplit(['/', '\\']).find(|s| !s.is_empty()).unwrap_or_default();
    let root = if base == ".git" { common_path.parent().unwrap_or(common_path) } else { common_path };
    local(root, Some(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_and_encode_component_match_reference() {
        let expected = format!("{:x}", Sha256::digest(b"remote:github.com/o/r"));
        assert_eq!(identity("remote", "github.com/o/r"), expected);
        assert_eq!(encode_component("AZaz09-_.!~*'()"), "AZaz09-_.!~*'()");
        assert_eq!(encode_component("a b/é\0\x1f\x7f"), "a%20b%2F%C3%A9%00%1F%7F");
    }

    #[test]
    fn normalize_remote_handles_schemes_ports_scp_and_hostnames() {
        assert_eq!(normalize_remote("HTTPS://GitHub.com/Owner/Repo.git").as_deref(), Some("github.com/Owner/Repo"));
        assert_eq!(normalize_remote("HtTp://host/a").as_deref(), Some("host/a"));
        assert_eq!(normalize_remote("SSH://git@host:0022/a/b.git").as_deref(), Some("host:22/a/b"));
        assert_eq!(normalize_remote("GIT://host:0000/a").as_deref(), Some("host:0/a"));
        assert_eq!(normalize_remote("http://[::1]:8080/a").as_deref(), Some("[::1]:8080/a"));
        assert_eq!(normalize_remote("http://[::1]/a").as_deref(), Some("[::1]/a"));
        assert_eq!(normalize_remote("https://host:999999/a"), None);
        assert_eq!(normalize_remote("ftp://host/a"), None);

        assert_eq!(normalize_remote("user:pass@host:a/b").as_deref(), Some("host/a/b"));
        assert_eq!(normalize_remote("host:Owner/Repo@v2").as_deref(), Some("host/Owner/Repo%40v2"));
        assert_eq!(normalize_remote("host:a@b").as_deref(), Some("host/a%40b"));
        assert_eq!(parse_scp("host:a@b:c"), Some(("b", "c")));
        assert_eq!(normalize_remote("host:a@b:c"), None);
        assert_eq!(normalize_remote("host:a@bb:c").as_deref(), Some("bb/c"));
        assert_eq!(normalize_remote("C:\\repo"), None);
        assert_eq!(normalize_remote("host:/abs"), None);
        assert_eq!(normalize_remote("host:a\nb"), None);
        assert_eq!(normalize_remote("https://a/b").as_deref(), Some("a/b"));
        assert_eq!(normalize_remote("a:b"), None);

        for bad in ["https://-a/x", "https://a-/x", "https://a..b/x", "https://a_b/x", "https://host/"] {
            assert_eq!(normalize_remote(bad), None, "{bad}");
        }
    }

    #[test]
    fn is_not_repo_matches_multiline_git_messages_only() {
        assert!(is_not_repo("hint: ignore\nfatal: not a git repository (or any of the parent directories): .git\n"));
        assert!(is_not_repo("fatal: not a git repository (or any parent up to mount point /mnt)"));
        assert!(!is_not_repo("warning: fatal: not a git repository (or any of the parent directories)"));
        assert!(!is_not_repo("fatal: permission denied"));
    }
}
