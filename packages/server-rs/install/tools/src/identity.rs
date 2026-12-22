//! Read the positional backend's persisted `server.serverId` from its configured YAML profile.

use super::Failure;
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Systemd,
    Windows,
}

impl Format {
    fn parse(raw: &str) -> Result<Self, Failure> {
        match raw {
            "systemd" => Ok(Self::Systemd),
            "windows" => Ok(Self::Windows),
            _ => Err(format!("unknown environment format {raw:?} (expected systemd or windows)").into()),
        }
    }
}

/// systemd `EnvironmentFile` unquotes values; the Windows supervisor passes them literally.
fn systemd_path(raw: &str) -> String {
    let value = raw.trim();
    if let Some(inner) = value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
        return inner.to_owned();
    }
    if let Some(inner) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        return unescape(inner, true);
    }
    unescape(value, false)
}

fn unescape(value: &str, double_quoted: bool) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some(next) if !double_quoted || matches!(next, '"' | '\\' | '$' | '`') => out.push(next),
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn parse_env(text: &str, format: Format) -> (Option<String>, Option<String>) {
    let (mut cli_config, mut home) = (None, None);
    for line in text.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let Some((key, raw_value)) = line.split_once('=') else { continue };
        let (key, value) = match format {
            Format::Systemd => (key.trim(), systemd_path(raw_value)),
            Format::Windows => (key, raw_value.to_owned()),
        };
        match (format, key) {
            (_, "CLI_CONFIG") => cli_config = Some(value),
            (Format::Systemd, "HOME") | (Format::Windows, "USERPROFILE") => home = Some(value),
            _ => {}
        }
    }
    (cli_config, home)
}

/// Lexical path resolution matching `path.resolve`: collapses `.`/`..` and strips trailing separators.
fn normalize_lexical(path: &Path) -> PathBuf {
    let abs = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for component in abs.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => out.push(component.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !out.has_root() {
                    out.push(component.as_os_str());
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

fn resolve_config(state: &Path, env_text: &str, format: Format) -> Result<PathBuf, Failure> {
    let (cli_config, home) = parse_env(env_text, format);
    let trimmed = cli_config.as_deref().unwrap_or("host.data").trim();
    let input = if trimmed.is_empty() { "~/.config/codenomad" } else { trimmed };
    let joined = if let Some(rest) = input.strip_prefix("~/") {
        let home = home.ok_or(match format {
            Format::Systemd => "HOME is missing from environment file",
            Format::Windows => "USERPROFILE is missing from environment file",
        })?;
        state.join(home).join(rest)
    } else {
        state.join(input)
    };
    let location = normalize_lexical(&joined);
    let lower = location.to_string_lossy().to_ascii_lowercase();
    let config = if lower.ends_with(".yaml") || lower.ends_with(".yml") {
        location
    } else if lower.ends_with(".json") {
        location.parent().unwrap_or(&location).join("config.yaml")
    } else {
        location.join("config.yaml")
    };
    Ok(config)
}

/// Accepts simple (32 hex), hyphenated, braced `{...}` and `urn:uuid:` (case-insensitive) UUIDs;
/// emits lowercase hyphenated.
fn parse_uuid(raw: &str) -> Option<String> {
    if raw.len() == 32 && raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        let s = raw.to_ascii_lowercase();
        return Some(format!("{}-{}-{}-{}-{}", &s[0..8], &s[8..12], &s[12..16], &s[16..20], &s[20..32]));
    }
    let inner = if let Some(braced) = raw.strip_prefix('{').and_then(|s| s.strip_suffix('}')) {
        braced
    } else if let Some((prefix, rest)) = raw.split_at_checked(9)
        && prefix.eq_ignore_ascii_case("urn:uuid:")
    {
        rest
    } else {
        raw
    };
    let bytes = inner.as_bytes();
    if bytes.len() != 36 {
        return None;
    }
    for (i, &b) in bytes.iter().enumerate() {
        let is_dash = matches!(i, 8 | 13 | 18 | 23);
        if is_dash != (b == b'-') || (!is_dash && !b.is_ascii_hexdigit()) {
            return None;
        }
    }
    Some(inner.to_ascii_lowercase())
}

pub fn read(state: &Path, env_file: &Path, format: Format) -> Result<String, Failure> {
    let env_text = fs::read_to_string(env_file)?;
    let config = resolve_config(state, &env_text, format)?;
    let yaml_text = fs::read_to_string(&config)?;
    let doc: serde_norway::Value = serde_norway::from_str(&yaml_text)?;
    let raw = doc
        .get("server")
        .and_then(|server| server.get("serverId"))
        .and_then(serde_norway::Value::as_str)
        .ok_or("server.serverId missing")?;
    parse_uuid(raw).ok_or_else(|| "invalid server.serverId".into())
}

pub fn print(state: &Path, env_file: &Path, format: &str) -> Result<(), Failure> {
    println!("{}", read(state, env_file, Format::parse(format)?)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    const UUID: &str = "ec7a951b-779c-411a-88df-24e64c907cbf";
    const OTHER: &str = "7e392a2d-0463-4ba4-b94a-655913c51632";

    fn temp_dir(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "cnrs-identity-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct Case {
        name: &'static str,
        format: Format,
        env: &'static str,
        files: &'static [(&'static str, &'static str)],
        expected: Option<&'static str>,
    }

    #[test]
    fn identity_resolution_and_uuid_forms() {
        const YAML: &str = "server:\n  serverId: ec7a951b-779c-411a-88df-24e64c907cbf\n";
        const OTHER_YAML: &str = "server:\n  serverId: 7e392a2d-0463-4ba4-b94a-655913c51632\n";
        let cases = [
            Case {
                name: "default host.data when CLI_CONFIG absent",
                format: Format::Systemd,
                env: "CNRS_SERVER_PASSWORD=secret\n",
                files: &[("host.data/config.yaml", YAML)],
                expected: Some(UUID),
            },
            Case {
                name: "last assignment wins",
                format: Format::Systemd,
                env: "CLI_CONFIG=first\nCLI_CONFIG=second\n",
                files: &[("first/config.yaml", YAML), ("second/config.yaml", OTHER_YAML)],
                expected: Some(OTHER),
            },
            Case {
                name: "systemd trims around key and unquotes single quotes",
                format: Format::Systemd,
                env: "  CLI_CONFIG = 'my profile/custom.yml'  \n",
                files: &[("my profile/custom.yml", YAML)],
                expected: Some(UUID),
            },
            Case {
                name: "systemd unquotes double quotes with escapes",
                format: Format::Systemd,
                env: "CLI_CONFIG=\"dir \\$1/cfg.yaml\"\n",
                files: &[("dir $1/cfg.yaml", YAML)],
                expected: Some(UUID),
            },
            Case {
                name: "systemd unescapes unquoted spaces",
                format: Format::Systemd,
                env: "CLI_CONFIG=my\\ dir/cfg.YML\n",
                files: &[("my dir/cfg.YML", YAML)],
                expected: Some(UUID),
            },
            Case {
                name: "windows ignores leading spaces on key and keeps literal value",
                format: Format::Windows,
                env: " CLI_CONFIG=ignored\nCLI_CONFIG=dir/cfg.yaml\n",
                files: &[("dir/cfg.yaml", YAML)],
                expected: Some(UUID),
            },
            Case {
                name: "windows does not unquote values",
                format: Format::Windows,
                env: "CLI_CONFIG='quoted.yml'\n",
                files: &[("quoted.yml", YAML)],
                expected: None,
            },
            Case {
                name: "json selects sibling config.yaml",
                format: Format::Systemd,
                env: "CLI_CONFIG=nested/settings.JSON\n",
                files: &[("nested/config.yaml", YAML)],
                expected: Some(UUID),
            },
            Case {
                name: "whitespace CLI_CONFIG falls back to ~/.config/codenomad via HOME",
                format: Format::Systemd,
                env: "HOME=userhome\nCLI_CONFIG=   \n",
                files: &[("userhome/.config/codenomad/config.yaml", YAML)],
                expected: Some(UUID),
            },
            Case {
                name: "tilde path uses USERPROFILE on windows and ignores HOME",
                format: Format::Windows,
                env: "HOME=wrong\nUSERPROFILE=winhome\nCLI_CONFIG=~/custom.yaml\n",
                files: &[("winhome/custom.yaml", YAML)],
                expected: Some(UUID),
            },
            Case {
                name: "tilde path fails when HOME is missing on systemd",
                format: Format::Systemd,
                env: "USERPROFILE=ignored\nCLI_CONFIG=~/custom.yaml\n",
                files: &[("ignored/custom.yaml", YAML)],
                expected: None,
            },
            Case {
                name: "whitespace CLI_CONFIG fails when USERPROFILE is missing on windows",
                format: Format::Windows,
                env: "HOME=ignored\nCLI_CONFIG=\n",
                files: &[("ignored/.config/codenomad/config.yaml", YAML)],
                expected: None,
            },
            Case {
                name: "simple uppercase UUID normalized to lowercase hyphenated",
                format: Format::Windows,
                env: "",
                files: &[("host.data/config.yaml", "server: {serverId: 'EC7A951B779C411A88DF24E64C907CBF'}\n")],
                expected: Some(UUID),
            },
            Case {
                name: "braced uppercase UUID normalized",
                format: Format::Systemd,
                env: "",
                files: &[("host.data/config.yaml", "server:\n  serverId: '{EC7A951B-779C-411A-88DF-24E64C907CBF}'\n")],
                expected: Some(UUID),
            },
            Case {
                name: "urn:uuid normalized",
                format: Format::Systemd,
                env: "",
                files: &[(
                    "host.data/config.yaml",
                    "server:\n  serverId: urn:uuid:EC7A951B-779C-411A-88DF-24E64C907CBF\n",
                )],
                expected: Some(UUID),
            },
            Case {
                name: "uppercase and mixed-case URN:UUID prefix accepted",
                format: Format::Systemd,
                env: "",
                files: &[(
                    "host.data/config.yaml",
                    "server:\n  serverId: Urn:UUID:ec7a951b-779c-411a-88df-24e64c907cbf\n",
                )],
                expected: Some(UUID),
            },
            Case {
                name: "non-ASCII serverId crossing byte 9 rejected without panic",
                format: Format::Systemd,
                env: "",
                files: &[("host.data/config.yaml", "server:\n  serverId: 'éééééééééééééééééé'\n")],
                expected: None,
            },
            Case {
                name: "malformed UUID rejected",
                format: Format::Windows,
                env: "",
                files: &[("host.data/config.yaml", "server:\n  serverId: ec7a-951b-779c-411a-88df-24e64c907cbf\n")],
                expected: None,
            },
            Case {
                name: "braced simple UUID rejected",
                format: Format::Systemd,
                env: "",
                files: &[("host.data/config.yaml", "server:\n  serverId: '{ec7a951b779c411a88df24e64c907cbf}'\n")],
                expected: None,
            },
            Case {
                name: "non-string serverId rejected",
                format: Format::Systemd,
                env: "",
                files: &[("host.data/config.yaml", "server:\n  serverId: 12345\n")],
                expected: None,
            },
            Case {
                name: "missing serverId rejected",
                format: Format::Systemd,
                env: "",
                files: &[("host.data/config.yaml", "server: {}\n")],
                expected: None,
            },
            Case {
                name: "invalid YAML rejected",
                format: Format::Systemd,
                env: "",
                files: &[("host.data/config.yaml", "server: [\n")],
                expected: None,
            },
            Case {
                name: "missing config file rejected",
                format: Format::Systemd,
                env: "CLI_CONFIG=absent.yml\n",
                files: &[],
                expected: None,
            },
        ];

        for case in cases {
            let root = temp_dir("case");
            let state = root.join("state");
            fs::create_dir_all(&state).unwrap();
            let env_file = root.join("codenomad-rs.env");
            fs::write(&env_file, case.env).unwrap();
            for (rel, content) in case.files {
                let path = state.join(rel);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, content).unwrap();
            }
            let actual = read(&state, &env_file, case.format).ok();
            assert_eq!(actual.as_deref(), case.expected, "case: {}", case.name);
            let _ = fs::remove_dir_all(&root);
        }
    }

    #[test]
    fn absolute_home_and_cli_config_override_state() {
        let root = temp_dir("abs");
        let state = root.join("state");
        let external = root.join("external");
        let home = root.join("home");
        fs::create_dir_all(&state).unwrap();
        fs::create_dir_all(&external).unwrap();
        fs::create_dir_all(home.join(".config/codenomad")).unwrap();
        fs::write(external.join("config.yaml"), format!("server:\n  serverId: {UUID}\n")).unwrap();
        fs::write(home.join(".config/codenomad/config.yaml"), format!("server:\n  serverId: {OTHER}\n")).unwrap();

        let env_abs = root.join("abs.env");
        fs::write(&env_abs, format!("CLI_CONFIG={}\n", external.display())).unwrap();
        assert_eq!(read(&state, &env_abs, Format::Windows).unwrap(), UUID);

        let env_home = root.join("home.env");
        fs::write(&env_home, format!("USERPROFILE={}\nCLI_CONFIG= \n", home.display())).unwrap();
        assert_eq!(read(&state, &env_home, Format::Windows).unwrap(), OTHER);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn unknown_format_rejected() {
        assert!(Format::parse("other").is_err());
    }
}
