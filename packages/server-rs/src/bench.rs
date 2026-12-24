//! Switches reserved for the qualification bench: the positional launch, the injected native
//! endpoint, fixture-only features and traces. `serve` ignores the positional launch, fixture
//! endpoints and Missions feature gates; other explicit `CNRS_FIXTURE_*` switches (startup,
//! tracing, ingress, PATH and registry guards) still take effect when set in the environment.
use std::{
    env,
    path::{Path, PathBuf},
    sync::{LazyLock, OnceLock},
};

use axum::{
    extract::{MatchedPath, Request},
    middleware::Next,
    response::Response,
};
use tokio_util::sync::CancellationToken;

mod fixture_daemon;
mod fixture_env;

fn on(name: &str) -> bool {
    env::var(name).as_deref() == Ok("1")
}

static FIXTURE_ROOT: OnceLock<PathBuf> = OnceLock::new();
static FIXTURE_ENDPOINT: OnceLock<(reqwest::Url, String)> = OnceLock::new();
pub(crate) use fixture_env::{
    allows_fixture_session_override, command, fixture_npm_registry, output, session_environment, spawn, status,
};

pub(crate) fn init_fixture_root(
    root: &str,
    private: &str,
    identity: &Path,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let private = crate::fs_util::paths::canonical(Path::new(""), private)
        .filter(|root| root.is_dir() && root.parent().is_some())
        .ok_or("The fixture requires an existing absolute local private root")?;
    fixture_env::require_marker(&private)?;
    let workspace = fixture_env::confined(&private, Path::new(root))
        .filter(|path| path.is_dir())
        .ok_or("Fixture workspace root must resolve inside its private root")?;
    fixture_env::validate(&private, identity)?;
    FIXTURE_ROOT.set(private).map_err(|_| "The fixture root is already set")?;
    fixture_env::capture_child_environment();
    Ok(workspace)
}

/// The fixture daemon (`CNRS_FIXTURE_URL`, `CNRS_FIXTURE_PASSWORD`), in place of the CLI lifecycle.
pub fn native_endpoint() -> Option<&'static (reqwest::Url, String)> {
    FIXTURE_ENDPOINT.get()
}
/// CLI admission checks run before a positional launch can validate and set its private root.
pub fn fixture_requested() -> bool {
    env::var_os("CNRS_FIXTURE_URL").is_some()
}

pub fn native_endpoint_set() -> bool {
    FIXTURE_ROOT.get().is_some()
}

pub(crate) fn fixture_root() -> Option<&'static Path> {
    FIXTURE_ROOT.get().map(PathBuf::as_path)
}

/// The database a positional fixture launch names for its injected daemon, which has no process to attest.
pub fn fixture_database() -> Option<PathBuf> {
    if crate::config::serve() || !native_endpoint_set() {
        return None;
    }
    fixture_opencode_path(Path::new(&env::var_os("OPENCODE_DB")?))
}

pub fn releases_fixture() -> Option<reqwest::Url> {
    if crate::config::serve() || !native_endpoint_set() {
        return None;
    }
    let url: reqwest::Url = env::var("CNRS_FIXTURE_RELEASES").ok()?.parse().expect("Invalid release fixture URL");
    assert!(
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none()
    );
    Some(url)
}

/// On a positional fixture launch every provider request is sent to a local recorder.
pub fn provider_fixture() -> Option<reqwest::Url> {
    if crate::config::serve() || !native_endpoint_set() {
        return None;
    }
    let raw = env::var_os("CNRS_FIXTURE_PROVIDERS")?;
    let url: reqwest::Url = raw.to_str().and_then(|v| v.parse().ok()).expect("Invalid provider fixture origin");
    assert!(
        url.scheme() == "http"
            && url.host_str() == Some("127.0.0.1")
            && url.port().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "Invalid provider fixture origin"
    );
    Some(url)
}

/// Under the fixture daemon (tests and bench), the automation bridge registry must lie in the
/// fixture's private home: never the user's real `automation-bridges/`, which their plugins probe.
pub fn private_registry(dir: &std::path::Path) -> bool {
    if isolated_opencode() {
        return fixture_opencode_path(dir).is_some();
    }
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    env::var_os("CNRS_FIXTURE_URL").is_none() || home.is_some_and(|home| inside(dir, &home))
}
fn inside(dir: &std::path::Path, home: &std::path::Path) -> bool {
    use std::path::Component::ParentDir;
    dir.is_absolute() && dir.starts_with(home) && !dir.components().any(|c| c == ParentDir)
}
#[cfg(test)]
#[test]
fn fixture_registry_stays_in_the_private_home() {
    let home = std::env::temp_dir().join("fixture-home");
    assert!(inside(&home.join("AppData/Local/CodeNomad/automation-bridges"), &home));
    assert!(!inside(&home.join("../real/AppData/Local/CodeNomad/automation-bridges"), &home));
    assert!(!inside(&std::env::temp_dir().join("real-user/AppData/Local"), &home));
    assert!(!inside(std::path::Path::new("relative/automation-bridges"), std::path::Path::new("relative")));
}
/// `CNRS_FIXTURE_PANIC=1`: panic at startup, to check the backtrace a desktop host logs.
pub fn panic_on_start() {
    if on("CNRS_FIXTURE_PANIC") {
        panic!("CNRS_FIXTURE_PANIC: bench-requested startup panic");
    }
}
/// Record Windows PATH registration in the marked installer fixture instead of touching HKCU.
pub fn fixture_user_path_registration(bin: &Path) -> Option<Result<(), String>> {
    if isolated_opencode() {
        return Some(Ok(()));
    }
    if !on("CNRS_FIXTURE_NO_USER_PATH") {
        return None;
    }
    Some((|| {
        if cfg!(windows)
            && let Some(root) = env::var_os("USERPROFILE").map(PathBuf::from)
            && fixture_env::require_marker(&root).is_ok()
        {
            let record = fixture_env::confined(&root, &root.join("user-path-registration.txt"))
                .filter(|_| fixture_env::confined(&root, bin).is_some())
                .ok_or("PATH registration escapes the private fixture root")?;
            std::fs::write(record, bin.to_string_lossy().as_bytes())
                .map_err(|error| format!("Could not record fixture PATH registration: {error}"))?;
        }
        Ok(())
    })())
}
/// A positional launch with an injected daemon has no authority over the host's OpenCode setup.
pub fn isolated_opencode() -> bool {
    native_endpoint_set()
}

pub async fn attest_fixture_daemon() -> Result<(), Box<dyn std::error::Error>> {
    if isolated_opencode() {
        FIXTURE_ENDPOINT.set(fixture_daemon::attest().await?).map_err(|_| "The fixture daemon was already attested")?;
    }
    Ok(())
}

pub fn checked_fixture_path(path: &Path) -> std::io::Result<std::borrow::Cow<'_, Path>> {
    if !isolated_opencode() {
        return Ok(std::borrow::Cow::Borrowed(path));
    }
    fixture_opencode_path(path)
        .map(std::borrow::Cow::Owned)
        .ok_or_else(|| std::io::Error::other("Path escapes the private fixture root"))
}

pub fn fixture_opencode_path(path: &Path) -> Option<PathBuf> {
    fixture_env::confined(FIXTURE_ROOT.get()?, path)
}

pub fn fixture_npm_prefix() -> Option<PathBuf> {
    fixture_opencode_path(&FIXTURE_ROOT.get()?.join("npm-prefix"))
}

/// Check installation paths before touching them; missing tails still require a confined ancestor.
pub fn check_opencode_path(path: &Path) -> Result<(), String> {
    if isolated_opencode() && fixture_opencode_path(path).is_none() {
        return Err("OpenCode installer path escapes the private fixture root".into());
    }
    Ok(())
}

pub fn ingress() -> bool {
    on("CNRS_FIXTURE_INGRESS")
}
pub fn missions_run() -> bool {
    !crate::config::serve() && on("CNRS_FIXTURE_MISSIONS_RUN")
}
pub fn missions_read() -> bool {
    !crate::config::serve() && on("CNRS_FIXTURE_MISSIONS_READ")
}
pub fn family_trace() -> bool {
    on("CNRS_FIXTURE_FAMILY_TRACE")
}
#[cfg(test)]
pub fn provision_fixture() -> Option<std::ffi::OsString> {
    env::var_os("CNRS_PROVISION_FIXTURE")
}

/// `CNRS_FIXTURE_STDIN_STOP=1`: a `shutdown` line on stdin stops the server gracefully.
pub fn stop_on_stdin(stop: CancellationToken) {
    if !on("CNRS_FIXTURE_STDIN_STOP") {
        return;
    }
    std::thread::spawn(move || {
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).is_ok() && line.trim() == "shutdown" {
            stop.cancel();
        }
    });
}

static ROUTE_TRACE: LazyLock<bool> = LazyLock::new(|| on("CNRS_FIXTURE_ROUTE_TRACE"));

pub(crate) fn fixture_route_tracing() -> bool {
    *ROUTE_TRACE && isolated_opencode()
}

/// Timing lines (`CNRS_FIXTURE_ROUTE_TRACE=1`); no paths or payloads.
pub fn route_trace(line: std::fmt::Arguments) {
    if *ROUTE_TRACE {
        println!("route-trace {line}");
    }
}

/// `<label> <elapsed>ms at <epoch ms>`.
pub fn trace_elapsed(label: &str, started: std::time::Instant) {
    route_trace(format_args!(
        "{label} {}ms at {}",
        started.elapsed().as_millis(),
        jiff::Timestamp::now().as_millisecond()
    ))
}

/// Refused requests on the HTTPS listener: log the static route, never a request target or body.
pub async fn refusal_trace(req: Request, next: Next) -> Response {
    if !*ROUTE_TRACE {
        return next.run(req).await;
    }
    let method = req.method().clone();
    let path = trace_route(&req).to_owned();
    let started = jiff::Timestamp::now().as_millisecond();
    let response = next.run(req).await;
    let status = response.status();
    if status.as_u16() >= 400 && !(status.as_u16() == 404 && path.ends_with("/session-favorites")) {
        route_trace(format_args!(
            "refusal {} {method} {path} at {started} took {}ms",
            status.as_u16(),
            jiff::Timestamp::now().as_millisecond() - started
        ));
    }
    response
}

fn trace_route(req: &Request) -> &str {
    req.extensions().get::<MatchedPath>().map(MatchedPath::as_str).unwrap_or("<unmatched>")
}

#[cfg(test)]
mod trace_tests {
    use super::*;
    use axum::{Router, http::StatusCode, middleware::from_fn, routing::get};

    #[tokio::test]
    async fn refusal_trace_uses_only_static_route_patterns() {
        const CHILD: &str = "CODENOMAD_TEST_INVITATION_TRACE";
        const SECRET: &str = "invitationSecretSentinel12345678";
        if env::var_os(CHILD).is_none() {
            let mut command = tokio::process::Command::new(env::current_exe().unwrap());
            #[cfg(windows)]
            command.creation_flags(0x0800_0000);
            let output = command
                .args(["--exact", "bench::trace_tests::refusal_trace_uses_only_static_route_patterns", "--nocapture"])
                .env(CHILD, "1")
                .env("CNRS_FIXTURE_ROUTE_TRACE", "1")
                .output()
                .await
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{stdout}\n{stderr}");
            assert!(stdout.contains("route-trace refusal 404 GET /remote-pair/{bad}"));
            assert!(stdout.contains("route-trace refusal 404 GET <unmatched>"));
            assert!(!stdout.contains(SECRET) && !stderr.contains(SECRET));
            return;
        }

        let refuse = || async { (StatusCode::NOT_FOUND, SECRET) };
        let routes =
            Router::new().route("/remote-pair/{bad}", get(refuse)).fallback(refuse).layer(from_fn(refusal_trace));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let stop = CancellationToken::new();
        let server = tokio::spawn(crate::shared::serve_local(listener, routes, stop.clone(), || {}));
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        for target in [format!("/remote-pair/{SECRET}?{SECRET}"), format!("/{SECRET}?{SECRET}")] {
            let response = client.get(format!("{base}{target}")).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert_eq!(response.text().await.unwrap(), SECRET);
        }
        stop.cancel();
        server.await.unwrap().unwrap();
    }
}
