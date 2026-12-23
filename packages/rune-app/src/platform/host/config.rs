use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs, io,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
pub(super) const TRIAL_DIRS: &[&str] = &[
    "home",
    "config",
    "temp",
    "working",
    "home/AppData/Roaming",
    "home/AppData/Local",
    "home/.config",
    "home/.local/share",
    "home/.local/state",
    "home/.cache",
];

#[cfg(windows)]
pub(crate) const SERVER_BINARY_NAME: &str = "codenomad-rs.exe";
#[cfg(not(windows))]
pub(crate) const SERVER_BINARY_NAME: &str = "codenomad-rs";

/// Explicit launch inputs; desktop mode uses the standard OS profile layout beside the sibling server.
#[derive(Clone)]
pub struct LaunchConfig {
    pub executable: PathBuf,
    pub working_directory: PathBuf,
    pub config_file: PathBuf,
    pub profile: String,
    selected_profile: String,
    pub config_identity: String,
    pub environment: BTreeMap<OsString, OsString>,
    pub startup_timeout: Duration,
    pub ephemeral_ports: bool,
    pub(super) persistent_root: Option<PathBuf>,
    pub(super) state_directory: Option<PathBuf>,
    pub(super) desktop_lock: Option<PathBuf>,
    #[allow(dead_code)]
    pub(super) attach_lock: Option<PathBuf>,
}
impl LaunchConfig {
    pub fn explicit(
        executable: PathBuf,
        working_directory: PathBuf,
        config_file: PathBuf,
        profile: &str,
        environment: BTreeMap<OsString, OsString>,
    ) -> io::Result<Self> {
        Self::with_profile(
            executable,
            working_directory,
            config_file,
            profile_name(profile)?,
            environment,
        )
    }

    fn with_profile(
        executable: PathBuf,
        working_directory: PathBuf,
        config_file: PathBuf,
        profile: String,
        environment: BTreeMap<OsString, OsString>,
    ) -> io::Result<Self> {
        if !executable.is_absolute()
            || !working_directory.is_absolute()
            || !config_file.is_absolute()
        {
            return Err(io::Error::other(
                "Explicit absolute host paths are required",
            ));
        }
        let config_identity = identity(&config_file)?;
        Ok(Self {
            executable,
            working_directory,
            config_file,
            selected_profile: profile.clone(),
            profile,
            config_identity,
            environment,
            startup_timeout: Duration::from_secs(60),
            ephemeral_ports: false,
            persistent_root: None,
            state_directory: None,
            desktop_lock: None,
            attach_lock: None,
        })
    }
    /// Standard autonomous desktop launch for the sibling `codenomad-rs` binary.
    pub fn desktop(executable: PathBuf) -> io::Result<Self> {
        let inherited: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
        let profile = crate::platform::data_profiles::active().map_err(io::Error::other)?;
        Self::desktop_for_profile(
            executable,
            &inherited,
            &profile.home,
            profile.config_file.clone(),
            &profile.key,
            profile.default_identity(),
        )
    }
    #[cfg(test)]
    pub(crate) fn desktop_with_env(
        executable: PathBuf,
        cwd: &Path,
        inherited: &BTreeMap<OsString, OsString>,
    ) -> io::Result<Self> {
        let home = resolve_home(inherited)
            .ok_or_else(|| io::Error::other("User home directory unavailable"))?;
        let profile = resolve_desktop_profile(
            env_string(inherited, "CODENOMAD_PROFILE").as_deref(),
            env_string(inherited, "CODENOMAD_UPDATE_CHANNEL").as_deref(),
        )?;
        let default_identity =
            codenomad_desktop_webview::normalize_config_identity(None, cwd, &home);
        let config_file = codenomad_desktop_webview::storage::config_identity_path(
            env_string(inherited, "CLI_CONFIG").as_deref(),
            cwd,
            &home,
        );
        Self::desktop_for_profile(
            executable,
            inherited,
            &home,
            config_file,
            &profile,
            &default_identity,
        )
    }

    fn desktop_for_profile(
        executable: PathBuf,
        inherited: &BTreeMap<OsString, OsString>,
        home: &Path,
        config_file: PathBuf,
        profile: &str,
        default_identity: &str,
    ) -> io::Result<Self> {
        if !executable.is_absolute() || !is_plain_file(&executable) {
            return Err(io::Error::other("Desktop server executable unavailable"));
        }
        if !home.is_dir() {
            return Err(io::Error::other("User home directory unavailable"));
        }
        let environment = desktop_environment(inherited);
        let mut config = Self::with_profile(
            executable,
            home.to_path_buf(),
            config_file,
            profile.to_owned(),
            environment,
        )?;
        let (state_root, state_dir, lock_path, attach_lock_path) = desktop_state_directory(
            inherited,
            home,
            profile,
            &config.config_identity,
            default_identity,
        );
        ensure_state_parent(&state_root, &state_dir)?;
        config.state_directory = Some(state_dir);
        config.desktop_lock = Some(lock_path);
        config.attach_lock = Some(attach_lock_path);
        Ok(config)
    }
    /// Allocate one fresh test profile. Its root must not already exist.
    pub fn trial(executable: PathBuf, root: &Path, profile: &str) -> io::Result<Self> {
        let profile = Self::trial_profile(root, profile)?;
        fs::create_dir(root)?;
        Self::initialize(root)?;
        Self::isolated(executable, root, &profile)
    }
    pub fn persistent(executable: PathBuf, root: &Path, profile: &str) -> io::Result<Self> {
        super::persistent::prepare(executable, root, profile)
    }
    pub(crate) fn state_directory(&self) -> Option<PathBuf> {
        self.state_directory
            .clone()
            .or_else(|| self.persistent_root.as_ref().map(|root| root.join("rune")))
    }
    #[cfg(not(mobile))]
    #[allow(dead_code)]
    pub(crate) fn attach_lock(&self) -> Option<&Path> {
        self.attach_lock.as_deref()
    }
    pub(super) fn trial_profile(root: &Path, profile: &str) -> io::Result<String> {
        let profile = profile_name(profile)?;
        let lexical = root
            .to_string_lossy()
            .replace('\\', "/")
            .to_ascii_lowercase();
        // The service resolver ignores custom paths inside its retired installation root.
        // Refuse those roots before creating files so the absent CLI cannot trigger fallback.
        let retired = lexical
            .split('/')
            .collect::<Vec<_>>()
            .windows(4)
            .any(|parts| parts == [".local", "share", "codenomad", "opencode"]);
        if !profile.starts_with("trial-") || !root.is_absolute() {
            return Err(io::Error::other(
                "A trial profile and absolute private root are required",
            ));
        }
        if retired {
            return Err(io::Error::other(
                "Trial root conflicts with service binary discovery",
            ));
        }
        Ok(profile)
    }
    pub(super) fn initialize(root: &Path) -> io::Result<()> {
        for dir in TRIAL_DIRS {
            fs::create_dir_all(root.join(dir))?;
        }
        let config = root.join("config/config.yaml");
        // `serve` ignores the bench's CNRS_FIXTURE_URL. A custom absent CLI wins over
        // installed/PATH discovery and closes every trial's native-service boundary.
        let blocked_cli = root.join("disabled-opencode-cli");
        let settings = serde_json::json!({"server": {"opencodeBinary": blocked_cli}});
        fs::write(
            &config,
            serde_json::to_vec_pretty(&settings).map_err(io::Error::other)?,
        )?;
        Ok(())
    }
    pub(super) fn isolated(executable: PathBuf, root: &Path, profile: &str) -> io::Result<Self> {
        let config = root.join("config/config.yaml");
        let mut environment: BTreeMap<OsString, OsString> = std::env::vars_os()
            .filter(|(key, _)| {
                matches!(
                    key.to_string_lossy().to_ascii_uppercase().as_str(),
                    "PATH"
                        | "PATHEXT"
                        | "SYSTEMROOT"
                        | "WINDIR"
                        | "COMSPEC"
                        | "SYSTEMDRIVE"
                        | "PROCESSOR_ARCHITECTURE"
                        | "NUMBER_OF_PROCESSORS"
                        | "LANG"
                        | "LC_ALL"
                        | "LD_LIBRARY_PATH"
                        | "DYLD_LIBRARY_PATH"
                )
            })
            .collect();
        for (key, path) in [
            ("HOME", "home"),
            ("USERPROFILE", "home"),
            ("APPDATA", "home/AppData/Roaming"),
            ("LOCALAPPDATA", "home/AppData/Local"),
            ("XDG_CONFIG_HOME", "home/.config"),
            ("XDG_DATA_HOME", "home/.local/share"),
            ("XDG_STATE_HOME", "home/.local/state"),
            ("XDG_CACHE_HOME", "home/.cache"),
            ("TEMP", "temp"),
            ("TMP", "temp"),
            ("TMPDIR", "temp"),
        ] {
            environment.insert(key.into(), root.join(path).into_os_string());
        }
        environment.insert("CODENOMAD_REMOTE_CONTROL".into(), "disabled".into());
        let mut config = Self::explicit(
            executable,
            root.join("working"),
            config,
            &profile,
            environment,
        )?;
        config.ephemeral_ports = true;
        Ok(config)
    }
    pub(super) fn command(&self, cookie: &str) -> io::Result<Command> {
        // Revalidate public inputs just before spawning as a caller can retain a config.
        if self.selected_profile != self.profile
            || identity(&self.config_file)? != self.config_identity
            || !self.executable.is_absolute()
            || !self.working_directory.is_absolute()
        {
            return Err(io::Error::other("Host launch identity changed"));
        }
        let mut command = Command::new(&self.executable);
        command
            .env_clear()
            .envs(&self.environment)
            .current_dir(&self.working_directory)
            .arg("serve");
        if self.desktop_lock.is_none() {
            command.args(["--host", "127.0.0.1"]);
        } else {
            command.arg("--host-from-config");
        }
        command
            .args([
                "--auth-cookie-name",
                cookie,
                "--generate-token",
                "--unrestricted-root",
                "--https",
                "true",
                "--http",
                "true",
            ])
            .env("CLI_CONFIG", &self.config_file)
            .env("CODENOMAD_PROFILE", &self.profile)
            .env("CODENOMAD_UPDATE_CHANNEL", &self.profile)
            .env("CODENOMAD_PROFILE_CONFIG_IDENTITY", &self.config_identity)
            .env("CODENOMAD_NATIVE_PARENT", "1")
            .env(
                "CODENOMAD_NATIVE_BROWSER_AUTOMATION",
                if cfg!(any(
                    target_os = "windows",
                    target_os = "macos",
                    target_os = "linux"
                )) {
                    "1"
                } else {
                    "0"
                },
            )
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if self.ephemeral_ports {
            command.args(["--http-port", "0", "--https-port", "0"]);
        }
        Ok(command)
    }
}

pub(crate) fn profile_name(raw: &str) -> io::Result<String> {
    codenomad_desktop_webview::parse_profile_name(raw).map_err(io::Error::other)
}
pub(super) fn identity(path: &Path) -> io::Result<String> {
    if !path.is_absolute() {
        return Err(io::Error::other(
            "An absolute configuration source is required",
        ));
    }
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    let text = normalized
        .to_str()
        .ok_or_else(|| io::Error::other("Configuration identity must be Unicode"))?;
    if text.contains('\0') {
        return Err(io::Error::other("Invalid configuration identity"));
    }
    Ok(if cfg!(windows) {
        text.replace('/', "\\").to_ascii_lowercase()
    } else {
        text.into()
    })
}

fn unlinked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        !meta.file_type().is_symlink() && meta.file_attributes() & 0x400 == 0
    }
    #[cfg(not(windows))]
    {
        !meta.file_type().is_symlink()
    }
}

fn is_plain_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file() && unlinked(&meta))
}

/// Find the sibling `codenomad-rs` strictly inside `current_exe`'s directory, never via `PATH`
/// and never following a symlink or reparse point.
pub(crate) fn discover_sibling_server(current_exe: &Path) -> Option<PathBuf> {
    if !current_exe.is_absolute() {
        return None;
    }
    let dir = current_exe.parent()?;
    let candidate = dir.join(SERVER_BINARY_NAME);
    is_plain_file(&candidate).then_some(candidate)
}

fn env_os<'a>(env: &'a BTreeMap<OsString, OsString>, name: &str) -> Option<&'a OsString> {
    env.iter()
        .find(|(key, _)| key.to_str().is_some_and(|k| k.eq_ignore_ascii_case(name)))
        .map(|(_, value)| value)
}

#[cfg(test)]
fn env_string(env: &BTreeMap<OsString, OsString>, name: &str) -> Option<String> {
    env_os(env, name).and_then(|value| value.to_str().map(str::to_owned))
}

#[cfg(test)]
fn resolve_desktop_profile(
    profile: Option<&str>,
    legacy_channel: Option<&str>,
) -> io::Result<String> {
    codenomad_desktop_webview::resolve_explicit_profile_key(profile, legacy_channel, true)
        .map(|profile| profile.unwrap_or_else(|| "stable".into()))
        .map_err(io::Error::other)
}

#[cfg(test)]
fn resolve_home(env: &BTreeMap<OsString, OsString>) -> Option<PathBuf> {
    let candidate = |name: &str| {
        env_os(env, name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    #[cfg(windows)]
    {
        candidate("USERPROFILE")
            .or_else(|| {
                let drive = env_string(env, "HOMEDRIVE")?;
                let path = env_string(env, "HOMEPATH")?;
                let joined = PathBuf::from(format!("{drive}{path}"));
                joined.is_absolute().then_some(joined)
            })
            .or_else(|| candidate("HOME"))
    }
    #[cfg(not(windows))]
    {
        candidate("HOME")
    }
}

fn desktop_environment(inherited: &BTreeMap<OsString, OsString>) -> BTreeMap<OsString, OsString> {
    inherited
        .iter()
        .filter(|(key, _)| {
            let upper = key.to_string_lossy().to_ascii_uppercase();
            !upper.starts_with("RUNE_")
                && !upper.starts_with("CNRS_")
                && !codenomad_host_process::is_family_marker_env(&upper)
                && !matches!(
                    upper.as_str(),
                    "CLI_CONFIG"
                        | "CLI_HOST"
                        | "CLI_HTTP"
                        | "CLI_HTTPS"
                        | "CLI_HTTP_PORT"
                        | "CLI_HTTPS_PORT"
                        | "CLI_LAUNCH"
                        | "CLI_UPGRADE"
                        | "CLI_WORKSPACE_ROOT"
                        | "CLI_UNRESTRICTED_ROOT"
                        | "CODENOMAD_PROFILE"
                        | "CODENOMAD_UPDATE_CHANNEL"
                        | "CODENOMAD_PROFILE_CONFIG_IDENTITY"
                        | "CODENOMAD_NATIVE_PARENT"
                        | "CODENOMAD_NATIVE_BROWSER_AUTOMATION"
                        | "CODENOMAD_AUTOMATION_RELAUNCH"
                        | "CODENOMAD_SERVER_PASSWORD"
                        | "CODENOMAD_SKIP_AUTH"
                        | "CODENOMAD_AUTH_COOKIE_NAME"
                        | "CODENOMAD_GENERATE_TOKEN"
                        | "CODENOMAD_BOOTSTRAP_TOKEN"
                        | "CODENOMAD_DEV"
                        | "ELECTRON_RUN_AS_NODE"
                        | "ELECTRON_NO_ASAR"
                )
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

#[cfg(not(mobile))]
pub(crate) fn standalone_state_directory(backend_base: &str) -> Option<PathBuf> {
    let inherited: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
    let profile = crate::platform::data_profiles::active().ok()?;
    // Persistence appends this same relative window path to the selected root.
    let window = crate::platform::window_restore::window_storage(Path::new(""))
        .map(|(path, ..)| path)
        .unwrap_or_default();
    standalone_state_directory_for(
        backend_base,
        &inherited,
        &profile.home,
        &profile.key,
        profile.config_identity(),
        profile.default_identity(),
        &window,
    )
}

#[cfg(not(mobile))]
pub(crate) fn profile_state_directory() -> Option<PathBuf> {
    let profile = crate::platform::data_profiles::active().ok()?;
    let inherited = std::env::vars_os().collect();
    let (root, directory, _, _) = desktop_state_directory(
        &inherited,
        &profile.home,
        &profile.key,
        profile.config_identity(),
        profile.default_identity(),
    );
    ensure_state_parent(&root, &directory).ok()?;
    Some(directory)
}

#[cfg(test)]
pub(crate) fn standalone_state_directory_with_env(
    backend_base: &str,
    cwd: &Path,
    inherited: &BTreeMap<OsString, OsString>,
) -> Option<PathBuf> {
    standalone_window_directory_with_env(backend_base, cwd, inherited, Path::new(""))
}

#[cfg(test)]
pub(super) fn standalone_window_directory_with_env(
    backend_base: &str,
    cwd: &Path,
    inherited: &BTreeMap<OsString, OsString>,
    window: &Path,
) -> Option<PathBuf> {
    use codenomad_desktop_webview::normalize_config_identity;

    let home = resolve_home(inherited).filter(|dir| dir.is_dir())?;
    let profile = resolve_desktop_profile(
        env_string(inherited, "CODENOMAD_PROFILE").as_deref(),
        env_string(inherited, "CODENOMAD_UPDATE_CHANNEL").as_deref(),
    )
    .ok()?;
    let config = env_string(inherited, "CLI_CONFIG");
    standalone_state_directory_for(
        backend_base,
        inherited,
        &home,
        &profile,
        &normalize_config_identity(config.as_deref(), cwd, &home),
        &normalize_config_identity(None, cwd, &home),
        window,
    )
}

#[cfg(any(not(mobile), test))]
fn standalone_state_directory_for(
    backend_base: &str,
    inherited: &BTreeMap<OsString, OsString>,
    home: &Path,
    profile: &str,
    config_identity: &str,
    default_identity: &str,
    window: &Path,
) -> Option<PathBuf> {
    let endpoint = codenomad_client::http::endpoint(backend_base).ok()?;
    let normalized = endpoint.trim_end_matches('/');
    let root = desktop_state_root(inherited, home);
    let base = root.join("CodeNomad").join("rune");
    let identity = codenomad_desktop_webview::StorageIdentity::new(profile, config_identity);
    if let Some(address) = env_os(inherited, "RUNE_BACKEND") {
        // Editing the destination keeps the launch registry. Never open the
        // destination's own drafts under that different generation.
        let launch = codenomad_client::http::endpoint(address.to_str()?).ok()?;
        let leaf = if launch == endpoint {
            format!("remote-direct-{}", identity.hex_id(normalized))
        } else {
            let key = identity.hex_id(&format!("{launch}\0{endpoint}"));
            format!("remote-via-{key}")
        };
        let directory = base.join(leaf);
        ensure_state_parent(&root, &directory).ok()?;
        return Some(directory);
    }

    // A sibling can create either root. Only this window's store takes precedence.
    let scoped = base.join(format!("remote-{}", identity.hex_id(normalized)));
    ensure_state_parent(&root, &scoped).ok()?;
    let primary = window.as_os_str().is_empty();
    let scoped_exists = plain_directory_exists(&scoped)?;
    if scoped_exists {
        let opened = if primary {
            scoped.join("window-policy.json").try_exists().ok()?
        } else {
            plain_directory_exists(&scoped.join(window))?
        };
        if opened {
            return Some(scoped);
        }
    }
    let legacy = base.join(format!("remote-{}", scope_suffix(profile, normalized)));
    if !plain_directory_exists(&legacy)? {
        return Some(if config_identity == default_identity && !scoped_exists {
            legacy
        } else {
            scoped
        });
    }
    #[cfg(not(mobile))]
    {
        let legacy_window = legacy.join(window);
        if !primary && !plain_directory_exists(&legacy_window)? {
            return Some(scoped);
        }
        let marker = legacy_window.join("window-policy.json");
        if !marker.try_exists().ok()? {
            return Some(scoped);
        }
        // Opening a foreign generation would clear the original owner's drafts.
        let saved = crate::platform::frame_file::read_plain_file(&marker)?;
        let (_, desktop, _, _) =
            desktop_state_directory(inherited, home, profile, config_identity, default_identity);
        let generation = crate::platform::storage::windows::registry_generation(&desktop).ok()?;
        if saved == generation.as_bytes() {
            return Some(legacy);
        }
    }
    Some(scoped)
}

#[cfg(any(not(mobile), test))]
fn plain_directory_exists(path: &Path) -> Option<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && unlinked(&meta) => Some(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Some(false),
        _ => None,
    }
}

fn desktop_state_root(env: &BTreeMap<OsString, OsString>, home: &Path) -> PathBuf {
    if cfg!(windows) {
        env_os(env, "LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join("AppData").join("Local"))
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else {
        env_os(env, "XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(|| home.join(".local").join("share"))
    }
}

fn desktop_state_directory(
    env: &BTreeMap<OsString, OsString>,
    home: &Path,
    profile: &str,
    config_identity: &str,
    default_identity: &str,
) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let root = desktop_state_root(env, home);
    let scope =
        codenomad_desktop_webview::profile_scope(profile, config_identity, default_identity);
    let leaf = if scope.scoped {
        scope.scope_name
    } else {
        "default".to_owned()
    };
    let base = root.join("CodeNomad").join("rune");
    let lock_path = base.join(format!("{leaf}.host.lock"));
    let attach_lock_path = base.join(format!("{leaf}.attach.lock"));
    let state_dir = base.join(leaf);
    (root, state_dir, lock_path, attach_lock_path)
}

#[cfg(all(not(test), not(mobile)))]
pub(crate) fn tauri_client_state_sources(directory: &Path) -> Vec<PathBuf> {
    let Ok(profile) = crate::platform::data_profiles::active() else {
        return Vec::new();
    };
    let (_, desktop, _, _) = desktop_state_directory(
        &std::env::vars_os().collect(),
        &profile.home,
        &profile.key,
        profile.config_identity(),
        profile.default_identity(),
    );
    if directory == desktop {
        profile.tauri_client_state_sources()
    } else {
        Vec::new()
    }
}

fn ensure_state_parent(root: &Path, state_dir: &Path) -> io::Result<()> {
    let parent = state_dir
        .parent()
        .ok_or_else(|| io::Error::other("Missing Rune state parent"))?;
    let relative = parent
        .strip_prefix(root)
        .map_err(|_| io::Error::other("Rune state directory outside base root"))?;
    fs::create_dir_all(root)?;
    if !fs::metadata(root)?.is_dir() {
        return Err(io::Error::other("Invalid Rune state base root"));
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(segment) = component else {
            return Err(io::Error::other("Invalid Rune state path segment"));
        };
        current.push(segment);
        match fs::create_dir(&current) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let meta = fs::symlink_metadata(&current)?;
        if !meta.is_dir() || !unlinked(&meta) {
            return Err(io::Error::other("Invalid Rune state directory"));
        }
    }
    Ok(())
}

/// First 16 lowercase hex chars of SHA-256(`"{profile}\0{config_identity}"`),
/// matching `dev-docs/DESKTOP_DATA_PROFILES.md`.
pub(crate) fn scope_suffix(profile: &str, config_identity: &str) -> String {
    codenomad_desktop_webview::profile_scope(profile, config_identity, config_identity).suffix
}
