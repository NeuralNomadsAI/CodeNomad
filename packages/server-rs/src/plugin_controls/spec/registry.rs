//! Registry package name validation (`validate-npm-package-name`) and loose `node-semver`
//! version/range matching (`npm-package-arg` `fromRegistry`).

use super::ParsedSpec;

/// Exact ECMAScript `encodeURIComponent(s) === s`.
fn is_uri_component_unencoded(s: &str) -> bool {
    s.bytes().all(|b| {
        b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')')
    })
}

/// Port of `validate-npm-package-name` `validForOldPackages`.
pub(super) fn validate_package_name(name: &str) -> bool {
    if name.is_empty()
        || name.starts_with('.')
        || name.starts_with('-')
        || name.starts_with('_')
        || name != crate::shared::js_trim(name)
        || name.eq_ignore_ascii_case("node_modules")
        || name.eq_ignore_ascii_case("favicon.ico")
    {
        return false;
    }
    if is_uri_component_unencoded(name) {
        return true;
    }
    if let Some(rest) = name.strip_prefix('@')
        && let Some((scope, pkg)) = rest.split_once('/')
        && !scope.is_empty()
        && !pkg.is_empty()
        && !pkg.contains('/')
        && !pkg.starts_with('.')
        && is_uri_component_unencoded(scope)
        && is_uri_component_unencoded(pkg)
    {
        return true;
    }
    false
}

/// Port of `fromRegistry` (`npm-package-arg/lib/npa.js:454-474`).
pub(super) fn from_registry(name: Option<String>, raw_spec: &str) -> Option<ParsedSpec> {
    let spec = crate::shared::js_trim(raw_spec);
    if is_valid_semver_version(spec) || is_valid_semver_range(spec) || is_uri_component_unencoded(spec) {
        Some(ParsedSpec::Registry { name })
    } else {
        None
    }
}

fn is_valid_build_meta(build: &str) -> bool {
    !build.is_empty()
        && build.split('.').all(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
}

fn is_valid_semver_version(spec: &str) -> bool {
    // `node-semver` `LOOSEPLAIN`: `[v=\s]*` (lowercase `v` and `=` only, never uppercase `V`).
    let s = spec.trim_start_matches(['v', '=']);
    let core = match s.split_once('+') {
        Some((c, build)) => {
            if !is_valid_build_meta(build) {
                return false;
            }
            c
        }
        None => s,
    };
    let (nums, pre) = core.split_once('-').unwrap_or((core, ""));
    let parts: Vec<&str> = nums.split('.').collect();
    if parts.len() != 3 || !parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    if core.contains('-') {
        if pre.is_empty() {
            return false;
        }
        for id in pre.split('.') {
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return false;
            }
        }
    }
    true
}

fn is_valid_semver_range(spec: &str) -> bool {
    let spec = crate::shared::js_trim(spec);
    if spec.is_empty() || spec == "*" {
        return true;
    }
    // `node-semver` loose mode splits on `||`, filters out invalid comparators within each branch,
    // and succeeds as long as at least one branch produces a non-empty comparator set (an empty
    // branch parses as `*`).
    spec.split("||").any(|raw_branch| {
        let branch = crate::shared::js_trim(raw_branch);
        if branch.is_empty() {
            return true;
        }
        let tokens: Vec<&str> = branch.split_whitespace().collect();
        let mut valid_any = false;
        let mut i = 0;
        while i < tokens.len() {
            let tok = tokens[i];
            if matches!(tok, ">" | ">=" | "<" | "<=" | "=" | "^" | "~" | "~>") {
                if i + 1 < tokens.len() && is_partial_version(tokens[i + 1]) {
                    valid_any = true;
                    i += 2;
                    continue;
                }
                i += 1;
                continue;
            }
            if is_comparator(tok) {
                valid_any = true;
            }
            i += 1;
        }
        valid_any
    })
}

fn is_comparator(tok: &str) -> bool {
    if matches!(tok, "*" | "x" | "X") {
        return true;
    }
    let rest = tok
        .strip_prefix(">=")
        .or_else(|| tok.strip_prefix("<="))
        .or_else(|| tok.strip_prefix("~>"))
        .or_else(|| tok.strip_prefix('>'))
        .or_else(|| tok.strip_prefix('<'))
        .or_else(|| tok.strip_prefix('='))
        .or_else(|| tok.strip_prefix('^'))
        .or_else(|| tok.strip_prefix('~'))
        .unwrap_or(tok);
    is_partial_version(rest)
}

fn is_partial_version(s: &str) -> bool {
    // `node-semver` `XRANGEPLAINLOOSE`: `[v=\s]*` (lowercase `v` and `=` only, never uppercase `V`).
    let s = s.trim_start_matches(['v', '=']);
    let core = match s.split_once('+') {
        Some((c, build)) => {
            if !is_valid_build_meta(build) {
                return false;
            }
            c
        }
        None => s,
    };
    let (nums, pre) = core.split_once('-').unwrap_or((core, ""));
    let parts: Vec<&str> = nums.split('.').collect();
    if !(1..=3).contains(&parts.len()) {
        return false;
    }
    let mut saw_wild = false;
    for part in parts {
        if matches!(part, "*" | "x" | "X") {
            saw_wild = true;
        } else if saw_wild || part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    if core.contains('-') {
        if pre.is_empty() || saw_wild {
            return false;
        }
        for id in pre.split('.') {
            if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
                return false;
            }
        }
    }
    true
}
