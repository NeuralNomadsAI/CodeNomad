//! Plugin package spec validation and identity normalization (`opencode/plugin-source-document.ts`,
//! `opencode/plugin-package-versions-contract.ts`, `opencode/integrations/recognition.ts`),
//! matching `npm-package-arg` 13.0.2 + `validate-npm-package-name` + `hosted-git-info`.

mod git;
mod registry;

use std::collections::BTreeSet;

use self::{
    git::{from_url, hosted_git_from_url, validate_git_committish},
    registry::{from_registry, validate_package_name},
};

pub(super) const PLUGIN_SOURCE_MAX_SPEC_LENGTH: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum SpecErrorCode {
    InvalidSpec,
    LocalPath,
    PluginId,
}

impl SpecErrorCode {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::InvalidSpec => "invalid-spec",
            Self::LocalPath => "local-path",
            Self::PluginId => "plugin-id",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ParsedSpec {
    Registry { name: Option<String> },
    Alias { name: Option<String>, target_name: String },
    Git { name: Option<String>, repository: String, is_file: bool },
    Local,
    Remote,
}

/// Validates a plugin source spec exactly as OpenCode's `plugin add` does.
pub(super) fn validate_plugin_source_spec(spec: &str) -> Result<(), (SpecErrorCode, &'static str)> {
    if spec.is_empty()
        || spec.len() > PLUGIN_SOURCE_MAX_SPEC_LENGTH
        || spec != crate::shared::js_trim(spec)
        || !spec.bytes().all(|b| (0x20..=0x7e).contains(&b))
    {
        return Err((SpecErrorCode::InvalidSpec, "Plugin package spec is invalid"));
    }
    let lower = spec.to_ascii_lowercase();
    if lower.contains("{env:") || lower.contains("{file:") {
        return Err((SpecErrorCode::InvalidSpec, "Configuration variables are not accepted in a plugin spec"));
    }
    if spec.starts_with('-') || spec.contains('*') || spec.starts_with("opencode.") {
        return Err((SpecErrorCode::PluginId, "Plugin activation selectors are not package specs"));
    }
    if is_local_prefix(spec) {
        return Err((SpecErrorCode::LocalPath, "Local plugin paths are not accepted"));
    }
    match parse_npa(spec) {
        Some(ParsedSpec::Registry { name: Some(_) }) | Some(ParsedSpec::Alias { .. }) => Ok(()),
        Some(ParsedSpec::Git { is_file: true, .. }) | Some(ParsedSpec::Local) => {
            Err((SpecErrorCode::LocalPath, "Local plugin paths are not accepted"))
        }
        Some(ParsedSpec::Git { is_file: false, .. }) => Ok(()),
        Some(ParsedSpec::Remote) => {
            Err((SpecErrorCode::InvalidSpec, "Only registry and Git plugin specs are accepted"))
        }
        Some(ParsedSpec::Registry { name: None }) | None => {
            Err((SpecErrorCode::InvalidSpec, "Plugin package spec is invalid"))
        }
    }
}

/// Registry package name for integration catalog recognition (`registryPackageName` in `recognition.ts`).
pub(crate) fn registry_package_name(spec: &str) -> Option<String> {
    match parse_npa(spec)? {
        ParsedSpec::Alias { target_name, .. } => Some(target_name.to_ascii_lowercase()),
        ParsedSpec::Registry { name: Some(name) } => Some(name.to_ascii_lowercase()),
        _ => None,
    }
}

/// Normalized package identity keys (`name:<pkg>`, `git:<repo>`) matching `pluginPackageIdentities`.
pub(super) fn plugin_package_identities(spec: &str) -> Vec<String> {
    let Some(parsed) = parse_npa(spec) else { return Vec::new() };
    let mut keys = BTreeSet::new();
    match parsed {
        ParsedSpec::Registry { name } => {
            if let Some(name) = name {
                keys.insert(format!("name:{}", name.to_ascii_lowercase()));
            }
        }
        ParsedSpec::Alias { name, target_name } => {
            if let Some(name) = name {
                keys.insert(format!("name:{}", name.to_ascii_lowercase()));
            }
            keys.insert(format!("name:{}", target_name.to_ascii_lowercase()));
        }
        ParsedSpec::Git { name, repository, .. } => {
            if let Some(name) = name {
                keys.insert(format!("name:{}", name.to_ascii_lowercase()));
            }
            if !repository.is_empty() {
                keys.insert(format!("git:{}", repository.to_ascii_lowercase()));
            }
        }
        ParsedSpec::Local | ParsedSpec::Remote => {}
    }
    keys.into_iter().collect()
}

/// `gitPluginRevision` (`plugin-package-versions-contract.ts`).
pub(super) fn git_plugin_revision<'a>(target: &str, version: Option<&'a str>) -> Option<&'a str> {
    let version = version?;
    if target.encode_utf16().count() > 4096 || !is_hex_revision(version) {
        return None;
    }
    matches!(parse_npa(target), Some(ParsedSpec::Git { .. })).then_some(version)
}

/// The alias a Git spec names its package with (`name@git+…`).
pub(super) fn git_alias(target: &str) -> Option<String> {
    match parse_npa(target)? {
        ParsedSpec::Git { name, .. } => name,
        _ => None,
    }
}

pub(super) fn valid_package_name(name: &str) -> bool {
    validate_package_name(name)
}

pub(super) fn is_hex_revision(value: &str) -> bool {
    matches!(value.len(), 40 | 64) && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_local_prefix(spec: &str) -> bool {
    let b = spec.as_bytes();
    if spec.starts_with("./")
        || spec.starts_with(".\\")
        || spec.starts_with("../")
        || spec.starts_with("..\\")
        || spec.starts_with('/')
        || spec.starts_with('\\')
        || spec.starts_with('~')
    {
        return true;
    }
    if b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\') {
        return true;
    }
    starts_with_ignore_ascii_case(spec, "file:") || starts_with_ignore_ascii_case(spec, "git+file:")
}

fn starts_with_ignore_ascii_case(s: &str, prefix: &str) -> bool {
    s.as_bytes().get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix.as_bytes()))
}

fn ends_with_ignore_ascii_case(s: &str, suffix: &str) -> bool {
    let n = s.len();
    let m = suffix.len();
    n >= m && s.as_bytes()[n - m..].eq_ignore_ascii_case(suffix.as_bytes())
}

fn is_file_type(s: &str) -> bool {
    ends_with_ignore_ascii_case(s, ".tgz")
        || ends_with_ignore_ascii_case(s, ".tar.gz")
        || ends_with_ignore_ascii_case(s, ".tar")
}

fn has_slashes(s: &str) -> bool {
    s.contains('/') || (cfg!(windows) && s.contains('\\'))
}

fn is_url_scheme(s: &str) -> bool {
    let rest = if starts_with_ignore_ascii_case(s, "git+") { &s[4..] } else { s };
    let Some(colon) = rest.find(':') else { return false };
    colon > 0 && rest.as_bytes()[..colon].iter().all(u8::is_ascii_alphabetic)
}

fn is_git_scp(s: &str) -> bool {
    let Some((user, after_at)) = s.split_once('@') else { return false };
    if user.is_empty() {
        return false;
    }
    let Some((host, path)) = after_at.split_once(':') else { return false };
    !host.is_empty() && !path.is_empty() && host.contains('.') && !host.contains(':')
}

fn is_file_spec(spec: &str) -> bool {
    if spec.is_empty() {
        return false;
    }
    if starts_with_ignore_ascii_case(spec, "file:") {
        return true;
    }
    let b = spec.as_bytes();
    if spec.starts_with('.') || spec.starts_with("~/") || spec.starts_with('/') {
        return true;
    }
    if cfg!(windows) && spec.starts_with('\\') {
        return true;
    }
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
}

fn is_alias_spec(spec: &str) -> bool {
    starts_with_ignore_ascii_case(spec, "npm:")
}

/// Port of `npa(arg)` (`npm-package-arg` 13.0.2 `lib/npa.js:23-114`).
fn parse_npa(arg: &str) -> Option<ParsedSpec> {
    parse_npa_depth(arg, 0)
}

fn parse_npa_depth(arg: &str, depth: u8) -> Option<ParsedSpec> {
    if arg.is_empty() || depth > 2 {
        return None;
    }
    let skip = arg.chars().next().map_or(0, char::len_utf8);
    let name_ends_at = arg[skip..].find('@').map(|i| i + skip);
    let name_part = name_ends_at.map_or(arg, |at| &arg[..at]);

    let (name, spec_owned): (Option<&str>, String) = if is_url_scheme(arg) {
        (None, arg.to_owned())
    } else if is_git_scp(arg) {
        (None, format!("git+ssh://{arg}"))
    } else if !name_part.starts_with('@') && (has_slashes(name_part) || is_file_type(name_part)) {
        (None, arg.to_owned())
    } else if let Some(at) = name_ends_at {
        let rest = &arg[at + 1..];
        (Some(name_part), if rest.is_empty() { "*".to_owned() } else { rest.to_owned() })
    } else if validate_package_name(arg) {
        (Some(arg), "*".to_owned())
    } else {
        (None, arg.to_owned())
    };

    resolve_npa(name, &spec_owned, depth)
}

fn resolve_npa(name: Option<&str>, spec: &str, depth: u8) -> Option<ParsedSpec> {
    let validated_name = match name {
        Some(n) => {
            if !validate_package_name(n) {
                return None;
            }
            Some(n.to_owned())
        }
        None => None,
    };

    if is_file_spec(spec) {
        return Some(ParsedSpec::Local);
    }
    if is_alias_spec(spec) {
        if depth > 0 {
            return None;
        }
        let sub = parse_npa_depth(&spec[4..], depth + 1)?;
        return match sub {
            ParsedSpec::Registry { name: Some(target_name) } => {
                Some(ParsedSpec::Alias { name: validated_name, target_name })
            }
            _ => None,
        };
    }

    if let Some((repository, committish)) = hosted_git_from_url(spec) {
        if !validate_git_committish(&committish) {
            return None;
        }
        return Some(ParsedSpec::Git { name: validated_name, repository, is_file: false });
    }

    if !spec.is_empty() && is_url_scheme(spec) {
        return from_url(validated_name, spec);
    }

    if !spec.is_empty() && (has_slashes(spec) || is_file_type(spec)) {
        return Some(ParsedSpec::Local);
    }

    from_registry(validated_name, spec)
}
