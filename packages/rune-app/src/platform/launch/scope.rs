//! Scope identity, lexical path normalization and launch-argument classification.

#[cfg(any(not(mobile), test))]
fn fnv1a_128(fields: &[(&str, &str)]) -> u128 {
    let mut hash = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d_u128;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let feed = |h: &mut u128, bytes: &[u8]| {
        for &byte in bytes {
            *h ^= u128::from(byte);
            *h = h.wrapping_mul(PRIME);
        }
    };
    for (tag, value) in fields {
        feed(&mut hash, tag.as_bytes());
        feed(&mut hash, b"=");
        feed(&mut hash, &(value.len() as u64).to_le_bytes());
        feed(&mut hash, b":");
        feed(&mut hash, value.as_bytes());
        feed(&mut hash, &[0]);
    }
    hash
}

/// Pure lexical Windows-style path normalization (never depends on filesystem existence).
#[cfg(any(not(mobile), test))]
fn normalize_lexical_path(raw: &str) -> String {
    let trimmed = raw.trim().replace('\\', "/");
    let (unc, body) = if trimmed
        .as_bytes()
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"//?/unc/"))
    {
        (true, trimmed[8..].trim_start_matches('/'))
    } else if let Some(stripped) = trimmed.strip_prefix("//?/") {
        (false, stripped)
    } else if trimmed.starts_with("//") {
        (true, trimmed.trim_start_matches('/'))
    } else {
        (false, trimmed.as_str())
    };
    let mut parts: Vec<&str> = Vec::new();
    let rooted = !unc && body.starts_with('/');
    for segment in body.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                let keep_prefix =
                    parts.len() == 1 && parts[0].len() == 2 && parts[0].as_bytes()[1] == b':';
                if !parts.is_empty() && !keep_prefix {
                    parts.pop();
                }
            }
            other => parts.push(other),
        }
    }
    let mut out = String::new();
    if unc {
        out.push_str("//");
    } else if rooted {
        out.push('/');
    }
    out.push_str(&parts.join("/"));
    if out.len() == 2 && out.as_bytes()[1] == b':' {
        out.push('/');
    }
    out.to_ascii_lowercase()
}

#[cfg(any(not(mobile), test))]
fn normalize_backend_token(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let (authority, tail) = rest
            .find(['/', '?', '#'])
            .map_or((rest, ""), |idx| (&rest[..idx], &rest[idx..]));
        format!(
            "{}://{}{}",
            scheme.to_ascii_lowercase(),
            authority.to_ascii_lowercase(),
            tail
        )
    } else {
        trimmed.to_ascii_lowercase()
    }
}

pub(crate) fn is_qualification_arg(arg: &str) -> bool {
    arg == "--test-support-info"
        || arg == "--scene"
        || arg.starts_with("--scene=")
        || arg == "--snap"
        || arg.starts_with("--snap=")
        || arg == "--tree"
        || arg.starts_with("--tree=")
        || arg.starts_with("--probe-")
        || arg.starts_with("--gallery-")
}

#[cfg(any(not(mobile), test))]
fn is_drive_relative(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && !matches!(bytes.get(2), Some(b'/' | b'\\'))
}

#[cfg(any(not(mobile), test))]
fn is_absolute_lexical(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    let unc = raw.starts_with("\\\\") || raw.starts_with("//");
    let posix = !cfg!(windows) && raw.starts_with('/');
    drive || unc || posix
}

/// Normalizes `CLI_CONFIG` using the same directory/`config.json` -> `config.yaml` and default-path
/// collapse rules as the desktop config identity, returning `None` when a relative
/// or tilde path cannot be anchored lexically.
#[cfg(any(not(mobile), test))]
fn normalize_cli_config(raw: &str, cwd: Option<&str>, home: Option<&str>) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        return Some(String::new());
    }
    let home = home
        .map(str::trim)
        .filter(|h| !h.is_empty() && is_absolute_lexical(h));
    let expanded = if value == "~" {
        home?.to_owned()
    } else if let Some(rest) = value
        .strip_prefix("~/")
        .or_else(|| value.strip_prefix("~\\"))
    {
        format!("{}/{rest}", home?)
    } else if is_drive_relative(value) {
        return None;
    } else if is_absolute_lexical(value) {
        value.to_owned()
    } else {
        let dir = cwd
            .map(str::trim)
            .filter(|c| !c.is_empty() && is_absolute_lexical(c))?;
        format!("{dir}/{value}")
    };
    let mut normalized = normalize_lexical_path(&expanded);
    let leaf = normalized.rsplit('/').next().unwrap_or("");
    let ext = leaf
        .rsplit_once('.')
        .filter(|(stem, _)| !stem.is_empty())
        .map(|(_, ext)| ext);
    if ext.is_some_and(|e| e.eq_ignore_ascii_case("json")) {
        let prefix_len = normalized.len() - leaf.len();
        normalized = format!("{}config.yaml", &normalized[..prefix_len]);
    } else if !ext.is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
    {
        if !normalized.ends_with('/') {
            normalized.push('/');
        }
        normalized.push_str("config.yaml");
    }
    if let Some(h) = home {
        let default = normalize_lexical_path(&format!("{h}/.config/codenomad/config.yaml"));
        if normalized == default {
            return Some(String::new());
        }
    }
    Some(normalized)
}

#[cfg(any(not(mobile), test))]
#[derive(Default)]
pub(super) struct ScopeInputs<'a> {
    pub(super) args: &'a [String],
    pub(super) allow_new_window: bool,
    pub(super) headless: bool,
    pub(super) disabled: bool,
    pub(super) direct_scoped: bool,
    pub(super) profile: Option<&'a str>,
    pub(super) desktop_profile: Option<(&'a str, &'a str)>,
    pub(super) update_channel: Option<&'a str>,
    pub(super) cli_config: Option<&'a str>,
    pub(super) home: Option<&'a str>,
    pub(super) cwd: Option<&'a str>,
    pub(super) host_root: Option<&'a str>,
    pub(super) state_dir: Option<&'a str>,
    pub(super) backend: Option<&'a str>,
}

/// Resolves the collision-free scope identifier for launch coordination.
/// `allow_new_window` is `false` for pre-launch handoff (`--new-window` bypasses focusing an
/// existing window) and `true` for window ownership so surviving windows can take over.
#[cfg(any(not(mobile), test))]
pub(super) fn resolve_scope_id(input: ScopeInputs<'_>) -> Option<String> {
    if input.headless || input.disabled || input.direct_scoped {
        return None;
    }
    if input
        .args
        .iter()
        .any(|arg| is_qualification_arg(arg) || (!input.allow_new_window && separate_window(arg)))
    {
        return None;
    }
    let root_key = input
        .host_root
        .filter(|v| !v.trim().is_empty())
        .map(normalize_lexical_path)
        .unwrap_or_default();
    let raw_profile = input
        .profile
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .or_else(|| {
            if root_key.is_empty() {
                input
                    .update_channel
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
            } else {
                None
            }
        });
    let profile_key = if let Some((key, _)) = input.desktop_profile {
        key.to_owned()
    } else {
        match raw_profile {
            Some(raw) => {
                let valid = crate::host::profile_name(raw).ok()?;
                if matches!(valid.as_str(), "default" | "stable") {
                    String::from("default")
                } else {
                    valid
                }
            }
            None => String::from("default"),
        }
    };
    let config_key = if root_key.is_empty() {
        match (input.desktop_profile, input.cli_config) {
            (Some((_, config)), _) => config.to_owned(),
            (None, Some(raw)) => normalize_cli_config(raw, input.cwd, input.home)?,
            (None, None) => String::new(),
        }
    } else {
        String::new()
    };
    let state_key = input
        .state_dir
        .filter(|v| !v.trim().is_empty())
        .map(normalize_lexical_path)
        .unwrap_or_default();
    let backend_key = input
        .backend
        .filter(|v| !v.trim().is_empty())
        .map(normalize_backend_token)
        .unwrap_or_default();
    let digest = fnv1a_128(&[
        ("profile", &profile_key),
        ("config", &config_key),
        ("root", &root_key),
        ("state", &state_key),
        ("backend", &backend_key),
    ]);
    Some(format!("s{digest:032x}"))
}

#[cfg(any(not(mobile), test))]
pub(super) fn separate_window(arg: &str) -> bool {
    arg == "--new-window" || arg == "--restore-window" || arg.starts_with("--restore-window=")
}

#[cfg(not(mobile))]
pub(super) fn current_scope_id(allow_new_window: bool) -> Option<String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let direct_scoped = ["RUNE_BACKEND", "RUNE_WORKSPACE", "RUNE_SESSION"]
        .iter()
        .all(|key| super::super::setting(key).is_some());
    let disabled = super::super::setting("RUNE_DISABLE_SINGLE_INSTANCE").as_deref() == Some("1");
    let profile = super::super::setting("CODENOMAD_PROFILE");
    let update_channel = super::super::setting("CODENOMAD_UPDATE_CHANNEL");
    let cli_config = super::super::setting("CLI_CONFIG");
    let host_root = super::super::setting("RUNE_HOST_ROOT");
    let desktop_profile = if host_root
        .as_deref()
        .is_none_or(|root| root.trim().is_empty())
    {
        let active = super::super::data_profiles::active().ok()?;
        Some((active.key.as_str(), active.config_identity()))
    } else {
        None
    };
    let state_dir = super::super::setting("RUNE_STATE_DIR");
    let backend = super::super::setting("RUNE_BACKEND");
    let home = super::super::setting("USERPROFILE")
        .or_else(|| {
            let drive = super::super::setting("HOMEDRIVE")?;
            let path = super::super::setting("HOMEPATH")?;
            Some(format!("{drive}{path}"))
        })
        .or_else(|| super::super::setting("HOME"));
    let cwd = std::env::current_dir()
        .ok()
        .map(|path| path.to_string_lossy().into_owned());
    resolve_scope_id(ScopeInputs {
        args: &args,
        allow_new_window,
        headless: rune_theme_codenomad::shell::is_headless(),
        disabled,
        direct_scoped,
        profile: profile.as_deref(),
        desktop_profile,
        update_channel: update_channel.as_deref(),
        cli_config: cli_config.as_deref(),
        home: home.as_deref(),
        cwd: cwd.as_deref(),
        host_root: host_root.as_deref(),
        state_dir: state_dir.as_deref(),
        backend: backend.as_deref(),
    })
}
