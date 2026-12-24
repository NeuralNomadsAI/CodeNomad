use std::{
    env,
    ffi::{OsStr, OsString},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use crate::fs_util::paths;

const PRIVATE_DIRS: &[&str] = &[
    "HOME",
    "USERPROFILE",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "TEMP",
    "TMP",
    "TMPDIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_STATE_HOME",
    "XDG_CACHE_HOME",
    "XDG_RUNTIME_DIR",
];
const PRIVATE_OVERRIDES: &[&str] = &[
    "CLI_CONFIG",
    "CLI_LOG_DESTINATION",
    "CNRS_TLS_KEY",
    "CNRS_TLS_CERT",
    "CNRS_TLS_CA",
    "CNRS_OPENCODE_PROFILE_ROOT",
    "OPENCODE_TEST_HOME",
    "OPENCODE_CONFIG_DIR",
    "OPENCODE_CONFIG",
    "OPENCODE_DB",
    "npm_config_prefix",
    "npm_config_cache",
    "npm_config_userconfig",
    "npm_config_globalconfig",
    "ZDOTDIR",
    "NODE_EXTRA_CA_CERTS",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_SYSTEM",
    "GIT_TEMPLATE_DIR",
    "BASH_ENV",
    "ENV",
    "CLAUDE_CONFIG_DIR",
    "CLAUDE_SECURESTORAGE_CONFIG_DIR",
    "CODEX_HOME",
    "GEMINI_CLI_HOME",
    "GNUPGHOME",
    "CLOUDSDK_CONFIG",
    "AWS_SHARED_CREDENTIALS_FILE",
    "AWS_CONFIG_FILE",
];

static CHILD_ENVIRONMENT: OnceLock<Vec<(OsString, OsString)>> = OnceLock::new();

fn credential_variable(upper: &str) -> bool {
    ["_API_KEY", "_ACCESS_KEY", "_ACCESS_KEY_ID", "_TOKEN", "_SECRET", "_PASSWORD", "_COOKIE"]
        .iter()
        .any(|suffix| upper.ends_with(suffix))
        || upper == "OPENCODE_GO_WORKSPACE_ID"
}

pub(crate) fn allows_fixture_session_override(name: &str) -> bool {
    name.eq_ignore_ascii_case("CN_MIGRATION_TEST")
}

pub(super) fn capture_child_environment() {
    let _ = CHILD_ENVIRONMENT.set(
        env::vars_os()
            .filter(|(name, _)| {
                let name = name.to_string_lossy().to_ascii_uppercase();
                name.starts_with("LC_")
                    || PRIVATE_DIRS.iter().any(|key| name.eq_ignore_ascii_case(key))
                    || matches!(
                        name.as_str(),
                        "PATH"
                            | "PATHEXT"
                            | "NODEFAULTCURRENTDIRECTORYINEXEPATH"
                            | "SYSTEMROOT"
                            | "WINDIR"
                            | "SYSTEMDRIVE"
                            | "COMSPEC"
                            | "HOMEDRIVE"
                            | "HOMEPATH"
                            | "SHELL"
                            | "LANG"
                            | "LANGUAGE"
                            | "TZ"
                            | "GIT_CONFIG_NOSYSTEM"
                            | "GIT_CONFIG_GLOBAL"
                            | "GIT_CEILING_DIRECTORIES"
                            | "GIT_ALLOW_PROTOCOL"
                            | "GIT_TEMPLATE_DIR"
                            | "GIT_TERMINAL_PROMPT"
                    )
            })
            .collect(),
    );
}

pub(crate) fn fixture_npm_registry() -> Result<reqwest::Url, String> {
    env::var("npm_config_registry")
        .ok()
        .as_deref()
        .and_then(parse_npm_registry)
        .ok_or_else(|| "A loopback npm registry is required for OpenCode fixtures".into())
}

fn parse_npm_registry(raw: &str) -> Option<reqwest::Url> {
    reqwest::Url::parse(raw).ok().filter(|url| {
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port_or_known_default().is_some_and(|port| port != 0)
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

pub(crate) fn session_environment(root: &Path) -> Vec<(OsString, OsString)> {
    let mut snapshot = CHILD_ENVIRONMENT.get().cloned().unwrap_or_default();
    snapshot.retain(|(key, _)| !key.eq_ignore_ascii_case("GIT_ALLOW_PROTOCOL"));
    let registry = fixture_npm_registry().ok();
    let offline = if registry.is_none() { "true" } else { "false" };
    snapshot.extend([
        ("GIT_ALLOW_PROTOCOL".into(), "file".into()),
        (
            "npm_config_registry".into(),
            registry.map_or_else(|| "http://127.0.0.1:0/".into(), |url| url.as_str().into()),
        ),
        ("npm_config_offline".into(), offline.into()),
        ("npm_config_audit".into(), "false".into()),
        ("npm_config_fund".into(), "false".into()),
    ]);
    for (name, default) in [
        ("npm_config_prefix", "npm-prefix"),
        ("npm_config_cache", "npm-cache"),
        ("npm_config_userconfig", ".fixture-user.npmrc"),
        ("npm_config_globalconfig", ".fixture-global.npmrc"),
    ] {
        snapshot.push((name.into(), env::var_os(name).unwrap_or_else(|| root.join(default).into_os_string())));
    }
    snapshot
}

#[cfg(test)]
#[test]
fn registry_uses_http_default_port_and_reserves_port_zero_for_offline_mode() {
    for (raw, port) in [("http://127.0.0.1:80/", 80), ("http://127.0.0.1/", 80), ("http://127.0.0.1:43210/", 43210)] {
        assert_eq!(parse_npm_registry(raw).and_then(|url| url.port_or_known_default()), Some(port), "{raw}");
    }
    for raw in ["http://127.0.0.1:0/", "http://127.0.0.1:80@registry.npmjs.org/", "http://registry.npmjs.org/"] {
        assert!(parse_npm_registry(raw).is_none(), "{raw}");
    }
}

pub(crate) fn command(program: impl AsRef<OsStr>) -> tokio::process::Command {
    let mut command = tokio::process::Command::new(program);
    if let Some(environment) = CHILD_ENVIRONMENT.get() {
        command.env_clear().envs(environment.iter().map(|(key, value)| (key, value)));
    }
    command
}

// Apply the policy at process creation, after command-specific cleanup and overrides.
fn prepare_child(command: &mut tokio::process::Command) -> std::io::Result<()> {
    let Some(environment) = CHILD_ENVIRONMENT.get() else { return Ok(()) };
    let spec = command.as_std();
    if matches!(spec.get_program().to_str(), Some("gh" | "glab" | "tea")) {
        return Err(std::io::Error::other("Forge CLI access is unavailable in private fixtures"));
    }
    if let Some(directory) = spec.get_current_dir() {
        crate::bench::checked_fixture_path(directory)?;
    }
    if spec.get_program() == "git" {
        let mut args = spec.get_args();
        // Server Git constructors put the global directory switch first.
        // A subcommand's `-C` is unrelated (for example `git diff -C`).
        while args.next().is_some_and(|arg| arg == "-C") {
            let directory = args.next().ok_or_else(|| std::io::Error::other("Missing fixture Git directory"))?;
            crate::bench::checked_fixture_path(Path::new(directory))?;
        }
    }
    let mut overrides = Vec::new();
    for (key, value) in command.as_std().get_envs() {
        let Some(value) = value else { continue };
        match key.to_str().unwrap_or("").to_ascii_uppercase().as_str() {
            "GIT_INDEX_FILE" => {
                crate::bench::checked_fixture_path(Path::new(value))?;
            }
            "LC_ALL" | "LANGUAGE" if value == "C" => {}
            "GIT_AUTHOR_NAME"
            | "GIT_AUTHOR_EMAIL"
            | "GIT_COMMITTER_NAME"
            | "GIT_COMMITTER_EMAIL"
            | "GIT_OPTIONAL_LOCKS"
            | "GIT_NO_REPLACE_OBJECTS"
            | "GIT_NO_LAZY_FETCH"
            | "GIT_LITERAL_PATHSPECS"
            | "GCM_INTERACTIVE"
            | "GH_PROMPT_DISABLED"
            | "GH_NO_UPDATE_NOTIFIER"
            | "GH_TELEMETRY"
            | "GH_PAGER"
            | "GLAB_NO_PROMPT"
            | "GLAB_CHECK_UPDATE"
            | "GLAB_SEND_TELEMETRY"
            | "GLAB_NOTIFY_SKILL_UPDATES"
            | "GLAB_PAGER"
            | "NO_COLOR" => {}
            _ => continue,
        }
        overrides.push((key.to_owned(), value.to_owned()));
    }
    command.env_clear().envs(environment.iter().map(|(key, value)| (key, value))).envs(overrides);
    Ok(())
}

pub(crate) fn spawn(command: &mut tokio::process::Command) -> std::io::Result<tokio::process::Child> {
    prepare_child(command)?;
    command.spawn()
}

pub(crate) async fn output(command: &mut tokio::process::Command) -> std::io::Result<std::process::Output> {
    prepare_child(command)?;
    command.output().await
}

pub(crate) async fn status(command: &mut tokio::process::Command) -> std::io::Result<std::process::ExitStatus> {
    prepare_child(command)?;
    command.status().await
}

pub(super) fn confined(root: &Path, path: &Path) -> Option<PathBuf> {
    if !paths::under(root, path) {
        return None;
    }
    let mut lexical = root.to_path_buf();
    let mut resolved = paths::resolve_under(root, root)?;
    for component in path.components().skip(root.components().count()) {
        lexical.push(component);
        resolved = paths::resolve_under(root, &lexical)?;
    }
    Some(resolved)
}

fn system_dirs() -> Result<Vec<PathBuf>, String> {
    if cfg!(windows) {
        let system = env::var_os("SystemRoot")
            .map(PathBuf::from)
            .and_then(|path| paths::canonical(Path::new(""), path))
            .ok_or("Fixture requires a local SystemRoot")?;
        if let Some(windir) = env::var_os("WINDIR")
            && paths::canonical(Path::new(""), PathBuf::from(windir)).as_ref() != Some(&system)
        {
            return Err("Fixture WINDIR must match SystemRoot".into());
        }
        let system32 = system.join("System32");
        if let Some(shell) = env::var_os("COMSPEC")
            && paths::canonical(Path::new(""), PathBuf::from(shell))
                != dunce::canonicalize(system32.join("cmd.exe")).ok()
        {
            return Err("Fixture COMSPEC must be the system cmd.exe".into());
        }
        Ok(vec![system32, system])
    } else {
        Ok(["/usr/bin", "/bin", "/usr/sbin", "/sbin"].into_iter().map(PathBuf::from).collect())
    }
}

pub(super) fn require_marker(root: &Path) -> Result<(), String> {
    let marker = confined(root, &root.join(".codenomad-fixture-root"));
    if marker.is_some_and(|path| std::fs::read(path).is_ok_and(|bytes| bytes == b"codenomad-native-fixture-v1\n")) {
        return Ok(());
    }
    Err("Fixture launch requires a previously allocated private root".into())
}

pub(super) fn validate(root: &Path, identity: &Path) -> Result<(), String> {
    let within = |name: &str, path: &Path| {
        confined(root, path).ok_or_else(|| format!("Fixture {name} must resolve inside its private root"))
    };
    for &name in PRIVATE_DIRS {
        let value = env::var_os(name).ok_or_else(|| format!("Fixture requires {name} inside its private root"))?;
        if !within(name, Path::new(&value))?.is_dir() {
            return Err(format!("Fixture {name} must be an existing directory"));
        }
    }
    let drive = env::var_os("HOMEDRIVE");
    let tail = env::var_os("HOMEPATH");
    if drive.is_some() || tail.is_some() {
        let mut home = drive.ok_or("Fixture HOMEDRIVE and HOMEPATH must be supplied together")?;
        home.push(tail.ok_or("Fixture HOMEDRIVE and HOMEPATH must be supplied together")?);
        if !within("HOMEDRIVE/HOMEPATH", Path::new(&home))?.is_dir() {
            return Err("Fixture HOMEDRIVE/HOMEPATH must name an existing directory".into());
        }
    }
    for (name, value) in env::vars_os() {
        let name = name.to_string_lossy();
        let upper = name.to_ascii_uppercase();
        if matches!(upper.as_str(), "HTTP_PROXY" | "HTTPS_PROXY" | "ALL_PROXY") {
            return Err(format!("Fixture must not inherit proxy variable {name}"));
        }
        let credentials =
            !matches!(upper.as_str(), "CNRS_FIXTURE_PASSWORD" | "CNRS_SERVER_PASSWORD") && credential_variable(&upper);
        if credentials
            || [
                "GIT_DIR",
                "GIT_WORK_TREE",
                "GIT_COMMON_DIR",
                "GIT_OBJECT_DIRECTORY",
                "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                "GIT_INDEX_FILE",
                "GIT_CONFIG",
                "GIT_CONFIG_COUNT",
                "GIT_CONFIG_PARAMETERS",
                "GIT_EXEC_PATH",
                "GIT_SSH",
                "GIT_SSH_COMMAND",
                "GIT_ASKPASS",
                "SSH_ASKPASS",
                "SSH_AUTH_SOCK",
                "NODE_OPTIONS",
                "LD_PRELOAD",
                "DYLD_INSERT_LIBRARIES",
            ]
            .iter()
            .any(|key| name.eq_ignore_ascii_case(key))
        {
            return Err(format!("Fixture must not inherit {name}"));
        }
        if PRIVATE_OVERRIDES.iter().any(|key| name.eq_ignore_ascii_case(key)) {
            if (name.eq_ignore_ascii_case("GIT_TEMPLATE_DIR") && value.is_empty())
                || (name.eq_ignore_ascii_case("CLI_LOG_DESTINATION") && value == "stdout")
            {
                continue;
            }
            within(&name, Path::new(&value))?;
        }
    }
    within("identity", identity)?;
    within("server data", &identity.with_extension("data"))?;

    if !matches!(env::var("GIT_CONFIG_NOSYSTEM").as_deref(), Ok("1")) {
        return Err("Fixture requires GIT_CONFIG_NOSYSTEM=1".into());
    }
    if !matches!(env::var("GIT_ALLOW_PROTOCOL").as_deref(), Ok("file:http:https:git")) {
        return Err("Fixture requires GIT_ALLOW_PROTOCOL=file:http:https:git".into());
    }
    if !env::var_os("GIT_CEILING_DIRECTORIES").is_some_and(|ceiling| {
        let mut entries = env::split_paths(&ceiling);
        entries.next().and_then(|path| paths::canonical(Path::new(""), path)).as_deref() == root.parent()
            && entries.next().is_none()
    }) {
        return Err("Fixture requires GIT_CEILING_DIRECTORIES to name its private root's parent".into());
    }
    let private_git = within("GIT_CONFIG_GLOBAL", &root.join(".fixture-gitconfig"))?;
    let global = env::var_os("GIT_CONFIG_GLOBAL").ok_or("Fixture requires its private GIT_CONFIG_GLOBAL")?;
    if within("GIT_CONFIG_GLOBAL", Path::new(&global))? != private_git
        || !std::fs::read(&private_git).is_ok_and(|bytes| bytes == b"[credential]\n\thelper =\n")
    {
        return Err("Fixture requires its private Git configuration with an empty credential helper".into());
    }
    let systems = system_dirs()?;
    let shell =
        if cfg!(windows) { systems[0].join("WindowsPowerShell/v1.0/powershell.exe") } else { PathBuf::from("/bin/sh") };
    let shell = dunce::canonicalize(shell).map_err(|_| "Fixture system shell is unavailable")?;
    let selected = env::var_os("SHELL").and_then(|path| paths::canonical(Path::new(""), PathBuf::from(path)));
    if selected.as_ref() != Some(&shell) {
        return Err("Fixture requires the system shell".into());
    }

    let mut allowed: Vec<_> = systems.into_iter().filter_map(|dir| dunce::canonicalize(dir).ok()).collect();
    if let Some(tools) = env::var_os("CNRS_FIXTURE_TOOL_DIRS") {
        for dir in env::split_paths(&tools) {
            let dir = paths::canonical(Path::new(""), dir)
                .filter(|dir| dir.is_dir())
                .ok_or("Fixture tool directories must be absolute local directories")?;
            allowed.push(dir);
        }
    }
    let search = env::var_os("PATH").ok_or("Fixture requires an allowlisted PATH")?;
    for entry in env::split_paths(&search) {
        let actual = paths::canonical(Path::new(""), &entry).filter(|dir| dir.is_dir());
        if !actual.is_some_and(|dir| allowed.contains(&dir)) {
            return Err(format!("Fixture PATH directory is not allowlisted: {}", entry.display()));
        }
    }
    Ok(())
}
