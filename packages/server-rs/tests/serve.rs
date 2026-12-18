//! The binary started as Tauri's `cli_manager.rs` starts the reference: same arguments and variables,
//! then the ready line, the token exchange, the UI, the TLS files and a clean stop over stdin.
#[path = "serve/config_and_capabilities.rs"]
mod config_and_capabilities;
#[path = "serve/desktop_launch.rs"]
mod desktop_launch;
#[path = "serve/harness_guards.rs"]
mod harness_guards;
#[path = "serve/lifecycle_and_logging.rs"]
mod lifecycle_and_logging;
#[path = "serve/opencode_fixture.rs"]
mod opencode_fixture;
#[path = "serve/remote_control_cli.rs"]
mod remote_control_cli;
#[path = "serve/settings_layout.rs"]
mod settings_layout;

use std::{
    fs,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::mpsc,
    time::timeout,
};

const COOKIE: &str = "codenomad_session_4242_1700000000000";
const PROD: [&str; 11] = [
    "serve",
    "--host",
    "127.0.0.1",
    "--auth-cookie-name",
    COOKIE,
    "--generate-token",
    "--unrestricted-root",
    "--https",
    "true",
    "--http",
    "true",
];

fn ci_enabled() -> bool {
    std::env::var_os("CI").is_some_and(|v| {
        let s = v.to_string_lossy();
        let trimmed = s.trim();
        !trimmed.is_empty() && !trimmed.eq_ignore_ascii_case("false") && trimmed != "0"
    })
}

fn is_loopback_host(raw: &str) -> bool {
    let trimmed = raw.trim();
    let stripped = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')).unwrap_or(trimmed);
    stripped.is_empty()
        || stripped.eq_ignore_ascii_case("localhost")
        || stripped.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.to_canonical().is_loopback())
}

fn assert_loopback_command(command: &std::process::Command) {
    let args: Vec<String> = command.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
    for pair in args.windows(2) {
        if pair[0] == "--host" {
            assert!(
                is_loopback_host(&pair[1]),
                "local serve tests must bind loopback only (set CI for wildcard host tests), got --host {}",
                pair[1]
            );
        }
    }
    for arg in &args {
        assert_ne!(arg, "--host-from-config", "local serve tests must use an explicit loopback host");
        if let Some(host) = arg.strip_prefix("--host=") {
            assert!(
                is_loopback_host(host),
                "local serve tests must bind loopback only (set CI for wildcard host tests), got --host={host}"
            );
        }
    }
    for (key, value) in command.get_envs() {
        let Some(value) = value else { continue };
        let key = key.to_string_lossy();
        let val = value.to_string_lossy();
        if key.eq_ignore_ascii_case("CODENOMAD_LOCKED_HOST") || key.eq_ignore_ascii_case("CLI_HOST") {
            assert!(
                is_loopback_host(&val),
                "local serve tests must bind loopback only (set CI for wildcard host tests), got {key}={val}"
            );
        } else if key.eq_ignore_ascii_case("CNRS_HTTPS_BIND") && !val.trim().is_empty() {
            assert!(
                val.trim().parse::<std::net::SocketAddr>().is_ok_and(|addr| addr.ip().to_canonical().is_loopback()),
                "local serve tests must bind loopback only (set CI for wildcard host tests), got {key}={val}"
            );
        }
    }
}

fn is_isolated_test_root(
    resolved: &Path,
    actual_home: Option<&Path>,
    temp_dir: Option<&Path>,
    allow_temp_under_home: bool,
) -> bool {
    let Some(home) = actual_home else { return false };
    if !resolved.starts_with(home) {
        return true;
    }
    // On Windows, default `%TEMP%` lives under `%USERPROFILE%` (`AppData\Local\Temp`).
    // Allow a dedicated child strictly inside that temp tree, never the home directory,
    // `%TEMP%` itself, or user config/data folders.
    allow_temp_under_home
        && temp_dir.is_some_and(|temp| {
            let under_temp_component = temp.strip_prefix(home).is_ok_and(|rel| {
                rel.components().any(|component| {
                    component
                        .as_os_str()
                        .to_str()
                        .is_some_and(|name| name.eq_ignore_ascii_case("temp") || name.eq_ignore_ascii_case("tmp"))
                })
            });
            temp != home && under_temp_component && resolved != temp && resolved.starts_with(temp)
        })
}

fn inside_git_tree(path: &Path) -> bool {
    let resolved = dunce::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    resolved.ancestors().any(|ancestor| {
        ancestor.file_name().is_some_and(|name| name.eq_ignore_ascii_case(".git"))
            || [".git", "HEAD", "commondir"].iter().any(|marker| fs::symlink_metadata(ancestor.join(marker)).is_ok())
    })
}

fn choose_scratch_base(temp: &Path, actual_home: Option<&Path>, cargo_tmp: Option<&Path>) -> PathBuf {
    let outside_home = |path: &Path| {
        dunce::canonicalize(path)
            .ok()
            .is_some_and(|canonical| actual_home.as_ref().is_none_or(|home| !canonical.starts_with(home)))
    };
    if outside_home(temp) && !inside_git_tree(temp) {
        return dunce::canonicalize(temp).expect("scratch directory was canonicalizable");
    }
    if let Some(cargo_tmp) = cargo_tmp
        && fs::create_dir_all(cargo_tmp).is_ok()
        && outside_home(cargo_tmp)
        && !inside_git_tree(cargo_tmp)
    {
        return dunce::canonicalize(cargo_tmp).expect("Cargo scratch directory was canonicalizable");
    }
    dunce::canonicalize(temp).unwrap_or_else(|_| temp.to_path_buf())
}

fn scratch_base() -> PathBuf {
    let temp = std::env::temp_dir();
    let actual_home = std::env::home_dir().and_then(|home| dunce::canonicalize(home).ok());
    let cargo_tmp = option_env!("CARGO_TARGET_TMPDIR").map(PathBuf::from);
    choose_scratch_base(&temp, actual_home.as_deref(), cargo_tmp.as_deref())
}

struct Server {
    child: Child,
    lines: mpsc::UnboundedReceiver<String>,
    root: PathBuf,
    config: PathBuf,
    pid: u32,
}

fn private_fixture_environment(command: &mut Command, root: &Path) {
    let profile = root.join("profile");
    fs::create_dir_all(&profile).unwrap();
    fs::write(root.join(".codenomad-fixture-root"), "codenomad-native-fixture-v1\n").unwrap();
    let git_config = root.join(".fixture-gitconfig");
    fs::write(&git_config, "[credential]\n\thelper =\n").unwrap();
    command
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", git_config)
        .env("GIT_CEILING_DIRECTORIES", root.parent().unwrap())
        .env("GIT_ALLOW_PROTOCOL", "file:http:https:git");
    for key in [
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
    ] {
        command.env(key, &profile);
    }
    #[cfg(windows)]
    {
        let profile = profile.to_str().unwrap();
        let (drive, tail) = profile.split_at(2);
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        command
            .env("HOMEDRIVE", drive)
            .env("HOMEPATH", tail)
            .env("SystemRoot", &system)
            .env("PATH", system.join("System32"))
            .env("SHELL", system.join("System32/WindowsPowerShell/v1.0/powershell.exe"))
            .env("ComSpec", system.join(r"System32\cmd.exe"));
    }
    #[cfg(not(windows))]
    command.env("PATH", "/usr/bin:/bin").env("SHELL", "/bin/sh");
}

async fn owned_mock(root: &Path, stub: axum::Router) -> (String, PathBuf) {
    use axum::{extract::Path as RoutePath, routing::get};
    use sha2::{Digest, Sha256};
    use uuid::Uuid;
    let id = Uuid::new_v4();
    let secret = Uuid::new_v4();
    let proof = root.join(format!("proof-{id}.json"));
    fs::write(&proof, serde_json::json!({"id":id,"secret":secret}).to_string()).unwrap();
    let stub = stub.route(
        "/__codenomad_fixture/{id}/{challenge}",
        get(move |RoutePath((received, challenge)): RoutePath<(Uuid, Uuid)>| async move {
            if received != id {
                return (axum::http::StatusCode::NOT_FOUND, String::new());
            }
            (axum::http::StatusCode::OK, format!("{:x}", Sha256::digest(format!("{secret}:{challenge}"))))
        }),
    );
    let native = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", native.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(native, stub).await.unwrap() });
    (url, proof)
}

impl Server {
    /// `exe` with the hosts' variables in a private home; the daemon endpoint is a placeholder.
    fn start(root: PathBuf, exe: &Path, args: &[&str]) -> Self {
        Self::start_with(root, exe, args, |command| {
            command
                .env("CODENOMAD_NATIVE_PARENT", "1")
                .env("CNRS_FIXTURE_URL", "http://127.0.0.1:9/")
                .env("CNRS_FIXTURE_PASSWORD", "placeholder");
        })
    }

    fn start_with(root: PathBuf, exe: &Path, args: &[&str], configure: impl FnOnce(&mut Command)) -> Self {
        let resolved = dunce::canonicalize(&root)
            .unwrap_or_else(|_| dunce::canonicalize(root.parent().unwrap()).unwrap().join(root.file_name().unwrap()));
        let actual_home = std::env::home_dir().and_then(|home| dunce::canonicalize(home).ok());
        let actual_temp = dunce::canonicalize(std::env::temp_dir()).ok();
        assert!(
            is_isolated_test_root(&resolved, actual_home.as_deref(), actual_temp.as_deref(), cfg!(windows)),
            "Test root is under the user's home: {}",
            resolved.display()
        );
        let (home, config, cwd) = (root.join("home"), root.join("config"), root.join("cwd"));
        for dir in [&home, &config, &cwd] {
            fs::create_dir_all(dir).unwrap();
        }
        let config = dunce::canonicalize(config).unwrap();
        assert!(config.starts_with(resolved), "Test config escapes the private root");
        let mut command = Command::new(exe);
        #[cfg(windows)]
        command.creation_flags(0x0800_0000);
        command.args(args).current_dir(&cwd).stdin(Stdio::piped()).stdout(Stdio::piped()).kill_on_drop(true);
        for (name, _) in std::env::vars_os() {
            let name = name.to_string_lossy().into_owned();
            let name = name.to_ascii_uppercase();
            if ["CODENOMAD_", "CLI_", "CNRS_", "XDG_"].iter().any(|prefix| name.starts_with(prefix)) {
                command.env_remove(name);
            }
        }
        let positional = args.first().is_some_and(|first| Path::new(first).is_absolute());
        if positional {
            command.env_clear();
        }
        configure(&mut command);
        command
            .env("CODENOMAD_GITHUB_REPO", "")
            .env("CLI_CONFIG", &config)
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .env("APPDATA", home.join("AppData/Roaming"))
            .env("LOCALAPPDATA", home.join("AppData/Local"))
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("XDG_STATE_HOME", home.join(".local/state"))
            .env("XDG_CACHE_HOME", home.join(".cache"));
        if positional {
            let private = Path::new(args.get(4).unwrap_or(&args[0]));
            private_fixture_environment(&mut command, private);
            command.env("CLI_CONFIG", private.join("config"));
        }
        if !ci_enabled() {
            assert_loopback_command(command.as_std());
        }
        let mut child = command.spawn().unwrap();
        let (tx, lines) = mpsc::unbounded_channel();
        let mut stdout = BufReader::new(child.stdout.take().unwrap()).lines();
        tokio::spawn(async move {
            while let Ok(Some(line)) = stdout.next_line().await {
                let _ = tx.send(line);
            }
        });
        let pid = child.id().unwrap();
        Self { child, lines, root, config, pid }
    }
    async fn line(&mut self) -> String {
        timeout(Duration::from_secs(60), self.lines.recv()).await.expect("stdout line within the hosts' 60 s").unwrap()
    }
    /// `cli_manager.rs`: the token, then the URL matched by its regular expression, then the remote URL.
    async fn ready(&mut self) -> (String, String, String) {
        let token = self.line().await.strip_prefix("CODENOMAD_BOOTSTRAP_TOKEN:").unwrap().to_owned();
        let ready = regex::Regex::new(r"(?i)^Local\s+Connection\s+URL\s*:\s*(https?://\S+)\s*$").unwrap();
        let url = ready.captures(&self.line().await).unwrap()[1].to_owned();
        assert!(url.starts_with("http://127.0.0.1:"));
        (token, url, self.line().await)
    }
    /// Stops the server over stdin without removing its scratch root so callers can inspect files.
    async fn stop_without_cleanup(mut self, before: &[u8]) {
        let mut stdin = self.child.stdin.take().unwrap();
        stdin.write_all(before).await.unwrap();
        stdin.write_all(b"codenomad:shutdown\n").await.unwrap();
        drop(stdin);
        while self.line().await != "CODENOMAD_SHUTDOWN_STATUS:complete" {}
        let exit = timeout(Duration::from_secs(30), self.child.wait()).await.expect("exit within 30 s").unwrap();
        assert!(exit.success());
        assert!(published(&self.bridges(), self.pid).is_empty(), "registration removed on stop");
    }
    /// `cli_manager.rs` stop: the command, end of input, the status line and exit within 30 s.
    async fn stop(self, before: &[u8]) {
        let root = self.root.clone();
        self.stop_without_cleanup(before).await;
        let _ = fs::remove_dir_all(&root);
    }
    /// `automationBridgeDirectory` of the child's private environment.
    fn bridges(&self) -> PathBuf {
        let home = self.root.join("home");
        if cfg!(windows) { home.join("AppData/Local/CodeNomad") } else { home.join(".config/codenomad") }
            .join("automation-bridges")
    }
}

/// Registration files of `pid` in `dir`.
fn published(dir: &Path, pid: u32) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(dir) else { return vec![] };
    let mark = format!("-{pid}-");
    entries.flatten().map(|e| e.path()).filter(|p| p.to_string_lossy().contains(&mark)).collect()
}

/// The user's own `automation-bridges/`, as this test process sees it.
fn user_bridges() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = match var("LOCALAPPDATA").filter(|_| cfg!(windows)) {
        Some(local) => local.join("CodeNomad"),
        None => match var("XDG_RUNTIME_DIR") {
            Some(runtime) => runtime.join("codenomad"),
            None => var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?.join(".config").join("codenomad"),
        },
    };
    Some(base.join("automation-bridges"))
}

fn scratch(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    scratch_base().join(format!("cnrs-{name}-{}-{nanos}", std::process::id()))
}

/// The request `cli_manager.rs` writes on a raw socket; the whole answer, which needs `Connection: close`.
async fn tauri_exchange(url: &str, token: &str) -> String {
    let url = reqwest::Url::parse(url).unwrap();
    let (host, port) = (url.host_str().unwrap().to_owned(), url.port().unwrap());
    let body = format!("{{\"token\":\"{token}\"}}");
    tokio::task::spawn_blocking(move || {
        use std::io::{Read, Write};
        let mut stream = std::net::TcpStream::connect((host.as_str(), port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        let request = format!(
            "POST /api/auth/token HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    })
    .await
    .unwrap()
}

fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).build().unwrap()
}

#[tokio::test]
async fn qualification_serve_offline() {
    // Record the effective release repository in a child instead of contacting a release server.
    const RECORD: &str = "CNRS_RELEASE_REPO_RECORD";
    if let Some(path) = std::env::var_os(RECORD) {
        fs::write(path, std::env::var("CODENOMAD_GITHUB_REPO").unwrap()).unwrap();
        return;
    }

    let root = scratch("offline");
    let record = root.join("repo");
    let args = ["--exact", "qualification_serve_offline"];
    let mut server = Server::start_with(root.clone(), &std::env::current_exe().unwrap(), &args, |command| {
        command.env_clear().env(RECORD, &record).env("CODENOMAD_GITHUB_REPO", "fixture/repo");
    });
    assert!(server.child.wait().await.unwrap().success());
    let repo = fs::read_to_string(record).unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(repo.is_empty());
}
