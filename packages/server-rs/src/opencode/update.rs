//! The selected OpenCode executable (`settings/binaries.ts`), its `--version` and `service --help` probes
//! (`spawn.ts`) and the update status (`opencode-update/service.ts` `getStatus`) with the npm release and
//! the running daemon's admission and capabilities.
use std::{cmp::Ordering, time::Duration};

use axum::{
    Json,
    body::Bytes,
    extract::{Query, State},
    http::{HeaderMap, StatusCode as Status},
    response::{IntoResponse, Response},
};
use serde_json::{Value, json};
use tokio::time::Instant;

use super::{
    admission::{self, MINIMUM_VERSION, Refusal},
    daemon, install, launch,
};
use crate::{Shared, shared::fastify};

const RECOMMENDED_VERSION: &str = "2.7.0";
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);

/// One bounded `execFile`: exit status, spawn or timeout error (`missing` for ENOENT) and output.
struct Run {
    status: Option<i32>,
    error: Option<String>,
    missing: bool,
    stdout: String,
    stderr: String,
}
async fn run(binary: &str, args: &[&str]) -> Run {
    let failed = |error: String, missing| Run {
        status: None,
        error: Some(error),
        missing,
        stdout: "".into(),
        stderr: "".into(),
    };
    let spec = match launch::spec(binary, args) {
        Ok(spec) => spec,
        Err(e) => return failed(e, false),
    };
    match daemon::execute(&spec, None, PROBE_TIMEOUT).await {
        Ok(out) => Run { status: Some(0), error: None, missing: false, stdout: out.stdout, stderr: out.stderr },
        Err(e) if e.code.is_some() => {
            Run { status: e.code, error: None, missing: false, stdout: e.output.stdout, stderr: e.output.stderr }
        }
        Err(e) => {
            // Node's message, without the `code X: ` prefix the lifecycle logs carry.
            let missing = e.detail.starts_with("code ENOENT");
            let message =
                e.detail.split_once(": ").filter(|(code, _)| code.starts_with("code ")).map_or(&*e.detail, |(_, m)| m);
            failed(message.into(), missing)
        }
    }
}

/// `parseBinaryVersion`: the first reported line, without `opencode ` or `v` prefixes.
struct Probe {
    valid: bool,
    version: Option<String>,
    error: Option<String>,
    missing: bool,
}
fn first_non_empty_line(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|l| !l.is_empty())
}

fn normalize_reported_version(reported: &str) -> &str {
    let rest = if reported.as_bytes().get(..8).is_some_and(|p| p.eq_ignore_ascii_case(b"opencode")) {
        let after_name = reported[8..].strip_prefix('2').unwrap_or(&reported[8..]);
        let trimmed = after_name.trim_start_matches(char::is_whitespace);
        if trimmed.len() < after_name.len() { trimmed } else { reported }
    } else {
        reported
    };
    if let Some(after_v) = rest.strip_prefix(['v', 'V']) {
        let digits = after_v.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && after_v.as_bytes().get(digits) == Some(&b'.') {
            return after_v;
        }
    }
    rest
}

fn is_service_namespace_prefix(first: &str, second: &str) -> bool {
    (first.eq_ignore_ascii_case("opencode") || first.eq_ignore_ascii_case("opencode2"))
        && second.eq_ignore_ascii_case("service")
}

fn is_ascii_digits(part: &str) -> bool {
    !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
}

fn parse_version(run: &Run) -> Probe {
    let failed = |error: String, missing| Probe { valid: false, version: None, error: Some(error), missing };
    if let Some(error) = &run.error {
        return failed(error.clone(), run.missing);
    }
    if run.status != Some(0) {
        let code = run.status.map_or("null".into(), |c| c.to_string());
        let detail =
            Some(run.stderr.trim()).filter(|s| !s.is_empty()).or(Some(run.stdout.trim()).filter(|s| !s.is_empty()));
        return failed(
            detail.map_or(format!("Exited with code {code}"), |d| format!("Exited with code {code}: {d}")),
            false,
        );
    }
    let version = first_non_empty_line(&run.stdout)
        .or_else(|| first_non_empty_line(&run.stderr))
        .map(|reported| normalize_reported_version(reported).to_owned());
    Probe { valid: true, version, error: None, missing: false }
}

/// `isOpenCodeServiceHelp`: the `service` namespace listing `start`, `status` and `get`.
fn service_help(stdout: &str, stderr: &str) -> bool {
    let output = daemon::help_output(stdout, stderr);
    let lines: Vec<&str> = output.lines().collect();
    let header = |l: &&str| l.trim().eq_ignore_ascii_case("SUBCOMMANDS") || l.trim().eq_ignore_ascii_case("Commands:");
    let Some(start) = lines.iter().position(header) else { return false };
    let end = lines[start + 1..].iter().position(header).unwrap_or(lines.len() - start - 1);
    let section = &lines[start + 1..][..end];
    let has_namespace = lines.iter().any(|l| {
        let mut words = l.split_whitespace();
        matches!((words.next(), words.next()), (Some(cli), Some(service)) if is_service_namespace_prefix(cli, service))
    });
    let listed = |command: &str| {
        section.iter().any(|l| {
            let mut words = l.split_whitespace();
            let first = match (words.next(), words.next()) {
                (Some(cli), Some(service)) if is_service_namespace_prefix(cli, service) => words.next(),
                (first, _) => first,
            };
            first.is_some_and(|w| w.eq_ignore_ascii_case(command))
        })
    };
    has_namespace && ["start", "status", "get"].iter().all(|c| listed(c))
}

/// `probeOpenCodeBinary`: a version, then a V2 `service` command, neither starting a daemon.
async fn validate_binary(binary: &str) -> Value {
    if binary.is_empty() {
        return json!({"valid": false, "error": "Missing binary path"});
    }
    let probe = parse_version(&run(binary, &["--version"]).await);
    if !probe.valid {
        return json!({"valid": false, "error": probe.error});
    }
    let mut result = json!({"valid": false});
    if let Some(version) = &probe.version {
        result["version"] = json!(version);
    }
    let help = run(binary, &["service", "--help"]).await;
    if let Some(error) = help.error {
        result["error"] = json!(error);
    } else if daemon::service_unavailable(&help.stdout, &help.stderr) {
        result["errorCode"] = json!("opencode_v2_required");
    } else if help.status == Some(0) {
        result["valid"] = json!(service_help(&help.stdout, &help.stderr));
    } else {
        let detail = Some(help.stderr.trim()).filter(|s| !s.is_empty()).unwrap_or(help.stdout.trim());
        let detail: String = String::from_utf16_lossy(&detail.encode_utf16().take(1024).collect::<Vec<_>>());
        let code = help.status.map_or("null".into(), |c| c.to_string());
        let suffix = if detail.is_empty() { String::new() } else { format!(": {detail}") };
        result["error"] = json!(format!("OpenCode service probe exited with code {code}{suffix}"));
    }
    result
}

/// `POST /api/storage/binaries/validate` `{ path }`; `opencode` and `opencode2` name the default installation.
pub async fn validate(headers: HeaderMap, bytes: Bytes) -> Response {
    let body = match fastify::body(&headers, &bytes) {
        Ok(Some(fastify::Body::Json(body))) => body,
        Ok(None) => json!({}),
        Ok(Some(fastify::Body::Text(_))) => Value::Null,
        Err(e) => return e.into_response(),
    };
    let Some(path) = body.get("path").and_then(Value::as_str) else {
        return (Status::BAD_REQUEST, Json(json!({"valid": false, "error": "Invalid request"}))).into_response();
    };
    let binary = if path == "opencode" || path == "opencode2" {
        install::plan::resolve_default().await.0
    } else {
        path.to_owned()
    };
    Json(validate_binary(&binary).await).into_response()
}

/// `^\d+\.\d+\.\d+$` or a historical V2 beta: versions this server can order.
fn comparable(version: &str) -> bool {
    if let Some(beta) = version.strip_prefix("0.0.0-beta-") {
        return is_ascii_digits(beta);
    }
    let mut parts = version.split('.');
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(major), Some(minor), Some(patch), None)
            if is_ascii_digits(major) && is_ascii_digits(minor) && is_ascii_digits(patch)
    )
}
/// `compareOpenCodeVersionStrings` for comparable versions (betas by number, releases by number).
fn compare(left: &str, right: &str) -> Ordering {
    let beta = |v: &str| v.strip_prefix("0.0.0-beta-").and_then(|n| n.parse::<u64>().ok());
    if let (Some(l), Some(r)) = (beta(left), beta(right)) {
        return l.cmp(&r);
    }
    let parts = |v: &str| {
        let core = v.trim().trim_start_matches(['v', 'V']).split('-').next().unwrap_or("");
        let number = |s: Option<&str>| {
            s.and_then(|s| {
                let digits = s.bytes().take_while(u8::is_ascii_digit).count();
                s[..digits].parse::<u64>().ok()
            })
            .unwrap_or(0)
        };
        let mut it = core.split('.');
        ([number(it.next()), number(it.next()), number(it.next())], v.contains('-'))
    };
    let ((l, l_pre), (r, r_pre)) = (parts(left), parts(right));
    l.cmp(&r).then(r_pre.cmp(&l_pre))
}

/// `canReplaceDaemon`: explicit troubleshooting can replace the same release, while keeping
/// the update path's authenticated-version fence against downgrades and unknown builds.
pub(crate) fn can_replace_daemon(installed: Option<&str>, running: Option<&str>) -> bool {
    match (installed, running) {
        (Some(installed), Some(running)) => {
            comparable(installed) && comparable(running) && compare(installed, running) != Ordering::Less
        }
        _ => false,
    }
}

/// Resolves the currently selected OpenCode executable `(resolved_path, source, is_default_selection)`.
pub(crate) async fn selected_binary(app: &crate::App) -> (String, Option<&'static str>, bool) {
    if app.native.is_pinned()
        && let Some(pinned) = app.native.binary()
    {
        return (pinned, None, false);
    }
    let user = install::plan::user_prefix();
    match launch::custom_binary(&app.settings).await {
        Some(path) => (path, None, false),
        None => {
            let (path, source) = install::plan::resolve_default().await;
            let path = match (source, &user) {
                (Some("user" | "managed"), Some(prefix)) => install::installed(prefix).binary,
                _ => path,
            };
            (launch::resolve(&path).await, source, true)
        }
    }
}

/// `readCurrentVersion`: probes `--version`, refusing quoted Windows paths and failed probes.
pub(crate) async fn read_current_version(binary: &str) -> Result<String, String> {
    if cfg!(windows) && binary.contains(['"', '\r', '\n']) {
        return Err("The configured OpenCode binary path is invalid".into());
    }
    let probe = parse_version(&run(binary, &["--version"]).await);
    if !probe.valid {
        return Err(probe.error.unwrap_or_else(|| "Unable to read OpenCode version".into()));
    }
    Ok(probe.version.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()).unwrap_or_else(|| "unknown".into()))
}

/// `OpenCodeUpdateService.getStatus` as JSON.
pub(crate) async fn status_value(app: &Shared, force: bool) -> Value {
    let plan = install::plan::plan(force).await;
    let user = install::plan::user_prefix();
    let prefix = plan.prefix.as_ref().or(user.as_ref()).map(|p| install::layout::Prefix { root: p.root.clone() });
    status_value_with(app, plan, || async move {
        match prefix.as_ref() {
            Some(prefix) => install::latest(prefix).await.ok(),
            None => None,
        }
    })
    .await
}

async fn status_value_with<F, Fut>(app: &Shared, plan: install::plan::Plan, fetch_latest: F) -> Value
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Option<String>>,
{
    let (latest, (binary, source, default_selection, current, missing, invalid, discovery)) =
        tokio::join!(fetch_latest(), async {
            let (binary, source, default_selection) = selected_binary(app).await;
            let probe = parse_version(&run(&binary, &["--version"]).await);
            let quoted = cfg!(windows) && binary.contains(['"', '\r', '\n']);
            let current = (probe.valid && !quoted).then(|| {
                probe.version.clone().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty()).unwrap_or("unknown".into())
            });
            let (missing, invalid) = if current.is_some() { (false, false) } else { (probe.missing, !probe.missing) };
            let discovery = if !missing && !invalid {
                let deadline = Instant::now() + daemon::TIMEOUT;
                match app.native.discover(&binary, deadline).await {
                    Err(_) => Some(Err(())),
                    Ok(None) => Some(Ok(None)),
                    Ok(Some(endpoint)) => {
                        let inspection = admission::inspect(app.native.client_for(&endpoint), &endpoint).await;
                        Some(Ok(Some((endpoint, inspection))))
                    }
                }
            } else {
                None
            };
            (binary, source, default_selection, current, missing, invalid, discovery)
        });
    let state = if invalid {
        "error"
    } else if missing {
        "missing"
    } else if current.as_deref().is_some_and(|c| !admission::below_minimum(c)) {
        "ready"
    } else {
        "update_required"
    };
    let update = match (&latest, &current) {
        (Some(latest), Some(current)) if comparable(current) => Some(compare(latest, current) == Ordering::Greater),
        (Some(_), None) => Some(true),
        _ => None,
    };
    let needs_shared = source == Some("user") && !install::path_registered();
    let notice = if default_selection { install::plan::notice(&plan) } else { json!({}) };
    let replaceable_or_foreign = notice.get("foreignInstallation").and_then(|v| v["path"].as_str()) == Some(&binary)
        || notice.get("legacyReplacement").and_then(|v| v["path"].as_str()) == Some(&binary);
    let can_upgrade = default_selection
        && !launch::wsl(&binary)
        && (!invalid || replaceable_or_foreign)
        && plan.prefix.is_some()
        && (update == Some(true) || needs_shared)
        && latest.as_deref().is_some_and(|version| !admission::below_minimum(version));
    let mut status = json!({"currentVersion": current, "latestVersion": latest, "updateAvailable": update,
        "canUpgrade": can_upgrade, "minimumVersion": MINIMUM_VERSION, "recommendedVersion": RECOMMENDED_VERSION,
        "state": state, "binaryPath": binary, "needsSharedInstallation": needs_shared,
        "target": if launch::wsl(&binary) { "wsl" } else { "host" }, "canRestart": false});
    if let Some(legacy) = notice.get("legacyReplacement") {
        status["legacyReplacement"] = legacy.clone();
    }
    if let Some(foreign) = notice.get("foreignInstallation") {
        status["foreignInstallation"] = foreign.clone();
    }
    if let Some(source) = source {
        status["installationSource"] = json!(source);
    }
    if latest.is_none() {
        status["checkError"] = json!("update_check_failed");
    }
    if let Some(discovery) = discovery {
        match discovery {
            Err(()) => {
                (status["serviceState"], status["serviceError"]) = (json!("error"), json!("service_check_failed"))
            }
            Ok(endpoint_and_inspection) => {
                let daemon_version = endpoint_and_inspection.as_ref().map(|(e, _)| e.version.clone());
                let older = endpoint_and_inspection.as_ref().is_some_and(|(e, _)| {
                    current.as_deref().is_some_and(|c| {
                        comparable(c) && comparable(&e.version) && compare(c, &e.version) == Ordering::Greater
                    })
                });
                if let Some((endpoint, _)) = &endpoint_and_inspection {
                    status["daemonVersion"] = json!(endpoint.version);
                }
                status["serviceState"] = json!("stopped");
                if let Some((_, inspection)) = endpoint_and_inspection {
                    match inspection {
                        Ok(capabilities) => {
                            status["serviceState"] = json!(if older { "restart_available" } else { "ready" });
                            status["state"] = json!("ready");
                            status["canReload"] = json!(app.native.can_reload() && capabilities.reload);
                        }
                        Err(Refusal::Unsupported { reason, .. }) => {
                            status["incompatibilityReason"] = json!(reason);
                            status["serviceState"] = json!(if older { "restart_required" } else { "incompatible" });
                        }
                        Err(Refusal::Failed(_) | Refusal::Missing(_)) => {
                            (status["serviceState"], status["serviceError"]) =
                                (json!("error"), json!("service_check_failed"))
                        }
                    }
                }
                let service_state = status["serviceState"].as_str().unwrap_or("");
                status["canRestart"] = json!(
                    app.native.can_restart()
                        && state == "ready"
                        && matches!(service_state, "ready" | "restart_required" | "restart_available")
                        && can_replace_daemon(current.as_deref(), daemon_version.as_deref())
                );
            }
        }
    }
    let effective = status["daemonVersion"].as_str().or(current.as_deref()).map(str::to_owned);
    if status.get("incompatibilityReason").is_none() && effective.as_deref().is_some_and(admission::below_minimum) {
        status["incompatibilityReason"] = json!("native_contract");
    }
    status["versionAssessment"] = json!(if status.get("incompatibilityReason").is_some() {
        "incompatible"
    } else if effective.as_deref() == Some(RECOMMENDED_VERSION) {
        "tested"
    } else {
        "untested"
    });
    status
}

/// `GET /api/opencode/update`: an explicit recheck refreshes the installation plan's cached probes,
/// and `local` leaves the registry alone for a client that only waits for the service to change.
pub async fn status(State(app): State<Shared>, Query(query): Query<Vec<(String, String)>>) -> Json<Value> {
    let flag = |name: &str| query.iter().filter(|(key, _)| key == name).map(|(_, value)| value.as_str()).eq(["1"]);
    if !flag("local") {
        return Json(status_value(&app, flag("recheck")).await);
    }
    let plan = install::plan::plan(false).await;
    let mut status = status_value_with(&app, plan, || async { None }).await;
    if let Some(fields) = status.as_object_mut() {
        fields.remove("checkError");
    }
    Json(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(status: i32, stdout: &str, stderr: &str) -> Run {
        Run { status: Some(status), error: None, missing: false, stdout: stdout.into(), stderr: stderr.into() }
    }

    #[test]
    fn versions_parse_and_order_like_the_reference() {
        assert_eq!(parse_version(&ran(0, "\n opencode 2.4.2\n", "")).version.as_deref(), Some("2.4.2"));
        assert_eq!(parse_version(&ran(0, "OpenCode2  V2.7.0", "")).version.as_deref(), Some("2.7.0"));
        assert_eq!(parse_version(&ran(0, "opencode2.7.0", "")).version.as_deref(), Some("opencode2.7.0"));
        assert_eq!(parse_version(&ran(0, "v12", "")).version.as_deref(), Some("v12"));
        assert_eq!(parse_version(&ran(0, "version 1.0", "")).version.as_deref(), Some("version 1.0"));
        assert_eq!(parse_version(&ran(0, "v.1", "")).version.as_deref(), Some("v.1"));
        assert_eq!(parse_version(&ran(0, "", "v2.5.0+build.1")).version.as_deref(), Some("2.5.0+build.1"));
        assert_eq!(parse_version(&ran(0, "custom-label", "")).version.as_deref(), Some("custom-label"));
        assert!(parse_version(&ran(0, "", "")).valid && parse_version(&ran(0, "", "")).version.is_none());
        assert_eq!(parse_version(&ran(2, "", " boom ")).error.as_deref(), Some("Exited with code 2: boom"));
        assert_eq!(parse_version(&ran(1, "", "")).error.as_deref(), Some("Exited with code 1"));
        assert_eq!(compare("2.10.0", "2.9.9"), Ordering::Greater);
        assert_eq!(compare("0.0.0-beta-9", "0.0.0-beta-10"), Ordering::Less);
        assert_eq!(compare("2.4.2", "2.4.2"), Ordering::Equal);
        assert!(
            comparable("0.0.0-beta-3")
                && comparable("2.4.2")
                && !comparable("2.4.2+x")
                && !comparable("unknown")
                && !comparable("0.0.0-beta-")
                && !comparable("2.4.2\n")
                && !comparable("2.4")
                && !comparable("2.4.2.1")
                && !comparable("2..2")
        );
    }

    #[test]
    fn service_help_needs_the_namespace_and_its_commands() {
        let help = "opencode service\n\nCommands:\n  opencode service start  Start\n  opencode service status\n  get   password\n";
        assert!(service_help(help, ""));
        assert!(!service_help("opencode service\n\nCommands:\n  start\n  status\n", ""));
        assert!(!service_help("Commands:\n  start\n  status\n  get\n", ""));
        assert!(service_help("", "\x1b[1mopencode2 service\x1b[0m\r\nSUBCOMMANDS\r\n start\r\n status\r\n get\r\n"));
    }

    #[tokio::test]
    async fn status_overlaps_registry_fetch_with_local_probe_and_discovery() {
        use std::sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering as AtomicOrdering},
        };
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = crate::shared::test_dir("update-status-overlap");
        std::fs::create_dir_all(&dir).unwrap();
        let cli = {
            #[cfg(windows)]
            {
                let path = dir.join("opencode-overlap.cmd");
                std::fs::write(&path, "@echo off\r\necho 2.7.0\r\n").unwrap();
                path
            }
            #[cfg(not(windows))]
            {
                use std::os::unix::fs::PermissionsExt;
                let path = dir.join("opencode-overlap");
                std::fs::write(&path, "#!/bin/sh\necho 2.7.0\n").unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
                path
            }
        };

        let body_field = |field: &str| json!({"requestBody": {"content": {"application/json": {"schema": {"properties": {field: {}}}}}}});
        let openapi = json!({
            "paths": {
                "/api/session/{sessionID}": {"patch": {}},
                "/api/form": {"get": {}},
                "/api/session/{sessionID}/form/{formID}": {"delete": {}},
                "/api/experimental/session/{sessionID}/wait": {"post": {}},
                "/api/session/{sessionID}/fork": {"post": body_field("before")},
                "/api/session/{sessionID}/command": {"post": body_field("name")},
                "/api/session/{sessionID}/permission/{requestID}/reply": {"post": body_field("decision")},
                "/api/session/{sessionID}/environment": {"put": {"requestBody": {"content": {"application/json":
                    {"schema": {"$ref": "#/components/schemas/Env"}}}}}},
                "/api/location/reload": {"post": {}},
            },
            "components": {"schemas": {
                "Env": {"properties": {"variables": {}}},
                "Session.Inbox.User": {"properties": {"time": {}}},
                "Session.Message.Assistant.Text": {"properties": {"native": {}}},
                "Session.Message.Compaction.Completed": {"properties": {"metadata": {}}},
            }},
        })
        .to_string();

        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let daemon_barrier = barrier.clone();
        let openapi_hits = Arc::new(AtomicUsize::new(0));
        let openapi_hits_srv = openapi_hits.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let daemon = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let (status, body) = if head.starts_with("GET /api/info ") {
                    ("200 OK", json!({"version": "2.7.0", "pid": 42, "urls": []}).to_string())
                } else if head.starts_with("GET /openapi.json ") {
                    openapi_hits_srv.fetch_add(1, AtomicOrdering::SeqCst);
                    let _ = tokio::time::timeout(Duration::from_secs(5), daemon_barrier.wait()).await;
                    ("200 OK", openapi.clone())
                } else {
                    ("404 Not Found", String::new())
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });

        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        assert!(
            settings
                .patch(crate::settings::Kind::Config, "server", &json!({"opencodeBinary": cli.to_string_lossy()}))
                .is_ok()
        );
        let app = Arc::new(crate::App::new(
            auth,
            0,
            dir.clone(),
            dir.clone(),
            true,
            settings,
            json!({}),
            crate::opencode::Native::test_connection(addr),
            cli.clone(),
            None,
            crate::files::watch::Watches::new(tx),
        ));

        let overlapped = Arc::new(AtomicBool::new(false));
        let overlapped_flag = overlapped.clone();
        let status = status_value_with(&app, install::plan::Plan::default(), || async move {
            if tokio::time::timeout(Duration::from_secs(5), barrier.wait()).await.is_ok() {
                overlapped_flag.store(true, AtomicOrdering::SeqCst);
            }
            Some("2.8.0".into())
        })
        .await;

        daemon.abort();
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(status["currentVersion"], "2.7.0");
        assert_eq!(status["latestVersion"], "2.8.0");
        assert_eq!(status["daemonVersion"], "2.7.0");
        assert_eq!(status["serviceState"], "ready");
        assert_eq!(openapi_hits.load(AtomicOrdering::SeqCst), 1);
        assert!(overlapped.load(AtomicOrdering::SeqCst), "registry fetch and admission must overlap concurrently");
    }

    #[tokio::test]
    async fn status_reports_discovery_errors_refusals_and_missing_binary_with_registry_results() {
        use std::sync::Arc;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = crate::shared::test_dir("update-status-branches");
        std::fs::create_dir_all(&dir).unwrap();
        let cli = {
            #[cfg(windows)]
            {
                let path = dir.join("opencode-branches.cmd");
                std::fs::write(&path, "@echo off\r\necho 2.7.0\r\n").unwrap();
                path
            }
            #[cfg(not(windows))]
            {
                use std::os::unix::fs::PermissionsExt;
                let path = dir.join("opencode-branches");
                std::fs::write(&path, "#!/bin/sh\necho 2.7.0\n").unwrap();
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
                path
            }
        };

        let make_app = |binary: &std::path::Path, addr: std::net::SocketAddr, cfg_name: &str| {
            let auth = crate::auth::Auth::new(crate::auth::Settings {
                username: "fixture".into(),
                password: None,
                file: None,
                cookie: "fixture".into(),
                token: false,
                managed_local: false,
                skip: true,
                idle: Duration::from_secs(60),
                absolute: Duration::from_secs(60),
            })
            .unwrap();
            let (tx, _rx) = tokio::sync::mpsc::channel(1);
            let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
                dir.join(cfg_name).to_str().unwrap(),
            ));
            assert!(
                settings
                    .patch(
                        crate::settings::Kind::Config,
                        "server",
                        &json!({"opencodeBinary": binary.to_string_lossy()})
                    )
                    .is_ok()
            );
            Arc::new(crate::App::new(
                auth,
                0,
                dir.clone(),
                dir.clone(),
                true,
                settings,
                json!({}),
                crate::opencode::Native::test_connection(addr),
                binary.to_path_buf(),
                None,
                crate::files::watch::Watches::new(tx),
            ))
        };

        // 1. Discovery failure (unreachable daemon) reports service_check_failed while keeping latestVersion.
        let stopped = crate::opencode::connection_tests::non_listening_socket();
        let closed_addr = stopped.local_addr().unwrap();
        let app_err = make_app(&cli, closed_addr, "cfg-err.yaml");
        let status =
            status_value_with(&app_err, install::plan::Plan::default(), || async { Some("2.8.0".into()) }).await;
        assert_eq!(status["serviceState"], "error");
        assert_eq!(status["serviceError"], "service_check_failed");
        assert_eq!(status["latestVersion"], "2.8.0");

        // 2. Unsupported daemon (below minimum) reports restart_required + native_contract.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let unsup_addr = listener.local_addr().unwrap();
        let unsup_srv = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let body = json!({"version": "2.4.1", "pid": 7, "urls": []}).to_string();
                let reply = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let app_unsup = make_app(&cli, unsup_addr, "cfg-unsup.yaml");
        let status =
            status_value_with(&app_unsup, install::plan::Plan::default(), || async { Some("2.8.0".into()) }).await;
        assert_eq!(status["serviceState"], "restart_required");
        assert_eq!(status["incompatibilityReason"], "native_contract");
        assert_eq!(status["latestVersion"], "2.8.0");
        unsup_srv.abort();

        // 3. Admission negotiation failure (/openapi.json HTTP 500) reports service_check_failed.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fail_addr = listener.local_addr().unwrap();
        let fail_srv = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let (code, body) = if head.starts_with("GET /api/info ") {
                    ("200 OK", json!({"version": "2.7.0", "pid": 8, "urls": []}).to_string())
                } else {
                    ("500 Internal Server Error", String::new())
                };
                let reply = format!(
                    "HTTP/1.1 {code}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let app_fail = make_app(&cli, fail_addr, "cfg-fail.yaml");
        let status =
            status_value_with(&app_fail, install::plan::Plan::default(), || async { Some("2.8.0".into()) }).await;
        assert_eq!(status["serviceState"], "error");
        assert_eq!(status["serviceError"], "service_check_failed");
        fail_srv.abort();

        // 4. Missing binary still reports latestVersion or checkError without attempting discovery.
        let missing = dir.join("does-not-exist-opencode");
        let app_missing = make_app(&missing, closed_addr, "cfg-missing.yaml");
        let status =
            status_value_with(&app_missing, install::plan::Plan::default(), || async { Some("2.8.0".into()) }).await;
        assert_eq!(status["state"], "missing");
        assert_eq!(status["latestVersion"], "2.8.0");
        assert!(status.get("serviceState").is_none());

        let status = status_value_with(&app_missing, install::plan::Plan::default(), || async { None }).await;
        assert_eq!(status["state"], "missing");
        assert_eq!(status["checkError"], "update_check_failed");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
