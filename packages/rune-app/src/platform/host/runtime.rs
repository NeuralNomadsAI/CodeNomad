//! Verified `<data>/runtime.json` reader, `serverVersion` mismatch detection, and graceful
//! loopback shutdown helper for an autonomous desktop `codenomad-rs` daemon.
//!
//! Never touches OpenCode or any non-loopback address.

use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    path::Path,
    time::{Duration, Instant},
};

pub(crate) const RUNTIME_FILE: &str = "runtime.json";
pub(crate) const LOCK_FILE: &str = "server.lock";
const MAX_RUNTIME_BYTES: u64 = 8 * 1024;
const MAX_HTTP_RESPONSE_BYTES: usize = 16 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(2);
const EXPECTED_SERVER_HEADER: &str = "X-CodeNomad-Expected-Server-Id";
const SHUTDOWN_TOKEN_HEADER: &str = "X-CodeNomad-Shutdown-Token";

fn valid_header_value(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(char::is_control)
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) struct RuntimeRecord {
    pub(crate) version: u32,
    pub(crate) pid: u32,
    pub(crate) start_id: String,
    pub(crate) url: String,
    pub(crate) port: u16,
    pub(crate) server_id: Option<String>,
    pub(crate) server_version: String,
    pub(crate) cookie_name: String,
    pub(crate) attach_token: Option<String>,
    pub(crate) shutdown_token: Option<String>,
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_type().is_symlink() || meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn parse_canonical_loopback_port(url: &str) -> Option<u16> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    if rest.is_empty() || rest.starts_with('0') || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<u16>().ok().filter(|&port| port != 0)
}

/// Reads and validates `<data_dir>/runtime.json`, rejecting symlinks, reparse points, oversized
/// files, unknown schema versions, and non-canonical loopback URLs.
pub(crate) fn read_verified(data_dir: &Path) -> Option<RuntimeRecord> {
    let path = data_dir.join(RUNTIME_FILE);
    let meta = fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || is_link(&meta) || meta.len() > MAX_RUNTIME_BYTES {
        return None;
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(super::lease::o_nofollow());
    }
    let file = options.open(&path).ok()?;
    let opened_meta = file.metadata().ok()?;
    if !opened_meta.is_file() || is_link(&opened_meta) || opened_meta.len() > MAX_RUNTIME_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_RUNTIME_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_RUNTIME_BYTES {
        return None;
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    let version = u32::try_from(value.get("version")?.as_u64()?).ok()?;
    if version != 1 {
        return None;
    }
    let pid = u32::try_from(value.get("pid")?.as_u64()?)
        .ok()
        .filter(|&p| p != 0)?;
    let start_id = value
        .get("startId")?
        .as_str()
        .filter(|s| !s.is_empty())?
        .to_owned();
    let url = value.get("url")?.as_str()?.to_owned();
    let port = parse_canonical_loopback_port(&url)?;
    let server_id = match value.get("serverId") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => Some(v.as_str().filter(|s| !s.is_empty())?.to_owned()),
    };
    let server_version = value
        .get("serverVersion")?
        .as_str()
        .filter(|s| !s.is_empty())?
        .to_owned();
    let cookie_name = value
        .get("cookieName")?
        .as_str()
        .filter(|s| !s.is_empty())?
        .to_owned();
    let attach_token = match value.get("attachToken") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => Some(v.as_str().filter(|s| !s.is_empty())?.to_owned()),
    };
    let shutdown_token = match value.get("shutdownToken") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => Some(v.as_str().filter(|s| !s.is_empty())?.to_owned()),
    };
    Some(RuntimeRecord {
        version,
        pid,
        start_id,
        url,
        port,
        server_id,
        server_version,
        cookie_name,
        attach_token,
        shutdown_token,
    })
}

/// Returns `true` when the running server's reported version matches the desktop application's
/// expected version (ignoring optional leading `v` and surrounding whitespace).
#[allow(dead_code)]
pub(crate) fn versions_match(record: &RuntimeRecord, expected_version: &str) -> bool {
    fn normalize(raw: &str) -> &str {
        raw.trim().trim_start_matches('v')
    }
    let left = normalize(&record.server_version);
    let right = normalize(expected_version);
    !left.is_empty() && left == right
}

/// Non-blockingly probes whether `<data_dir>/server.lock` is currently held by a running server.
pub(crate) fn is_server_lock_held(data_dir: &Path) -> bool {
    let lock_path = data_dir.join(LOCK_FILE);
    let Ok(meta) = fs::symlink_metadata(&lock_path) else {
        return false;
    };
    if !meta.is_file() || is_link(&meta) {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        match OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(&lock_path)
        {
            Ok(_) => false,
            Err(err) if matches!(err.raw_os_error(), Some(32 | 33)) => true,
            Err(_) => false,
        }
    }
    #[cfg(not(windows))]
    {
        let mut options = OpenOptions::new();
        options.read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(super::lease::o_nofollow());
        }
        let Ok(file) = options.open(&lock_path) else {
            return false;
        };
        if !file.metadata().is_ok_and(|m| m.is_file() && !is_link(&m)) {
            return false;
        }
        matches!(file.try_lock(), Err(fs::TryLockError::WouldBlock))
    }
}

fn expected_server_header_line(expected_server_id: Option<&str>) -> Option<String> {
    match expected_server_id {
        None => Some(String::new()),
        Some(id) if valid_header_value(id) => Some(format!("{EXPECTED_SERVER_HEADER}: {id}\r\n")),
        Some(_) => None,
    }
}

/// Probes the public `GET http://127.0.0.1:<port>/api/auth/status` endpoint and returns `true`
/// when a live CodeNomad server answers HTTP 200 with a JSON auth-status object (and matches
/// `expected_server_id` when supplied via `X-CodeNomad-Expected-Server-Id`).
pub(crate) fn probe_auth_status(port: u16, expected_server_id: Option<&str>) -> bool {
    let Some(expected_header) = expected_server_header_line(expected_server_id) else {
        return false;
    };
    let req = format!(
        "GET /api/auth/status HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         {expected_header}\
         Connection: close\r\n\r\n"
    );
    let Some(response) = loopback_http_exchange(port, req.as_bytes()) else {
        return false;
    };
    if !http_status_ok(&response) {
        return false;
    }
    let Some(body) = decode_http_body(&response) else {
        return false;
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(body.trim()) else {
        return false;
    };
    json.get("authenticated")
        .and_then(serde_json::Value::as_bool)
        .is_some()
}

/// Probes authenticated `GET http://127.0.0.1:<port>/api/meta` using `cookie_pair` and returns
/// `Some(server_id)` when a live CodeNomad server answers HTTP 200 with a JSON object.
pub(crate) fn probe_meta_server_id(port: u16, cookie_pair: &str) -> Option<Option<String>> {
    if !valid_header_value(cookie_pair) {
        return None;
    }
    let req = format!(
        "GET /api/meta HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Cookie: {cookie_pair}\r\n\
         Connection: close\r\n\r\n"
    );
    let response = loopback_http_exchange_capped(port, req.as_bytes(), 64 * 1024)?;
    if !http_status_ok(&response) {
        return None;
    }
    let body = decode_http_body(&response)?;
    let json: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    if !json.is_object() {
        return None;
    }
    let server_id = json
        .get("serverId")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    Some(server_id)
}

/// Exchanges a `--desktop-daemon` `attachToken` via loopback `POST /api/auth/token`, returning
/// `(cookie_name, session_id)` from the `Set-Cookie` header.
pub(crate) fn exchange_attach_token(
    port: u16,
    attach_token: &str,
    expected_server_id: Option<&str>,
) -> Option<(String, String)> {
    if attach_token.is_empty()
        || attach_token
            .bytes()
            .any(|b| b <= 0x20 || b == b'"' || b == b'\\')
    {
        return None;
    }
    let expected_header = expected_server_header_line(expected_server_id)?;
    let body = format!("{{\"token\":\"{attach_token}\"}}");
    let auth_req = format!(
        "POST /api/auth/token HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Origin: http://127.0.0.1:{port}\r\n\
         {expected_header}\
         Content-Type: application/json\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {body}",
        body.len()
    );
    let auth_res = loopback_http_exchange(port, auth_req.as_bytes())?;
    if !http_status_ok(&auth_res) {
        return None;
    }
    let cookie = extract_set_cookie(&auth_res)?;
    let (name, value) = cookie.split_once('=')?;
    if name.is_empty() || value.is_empty() {
        return None;
    }
    Some((name.to_owned(), value.to_owned()))
}

/// Asks an autonomous desktop `codenomad-rs` daemon for `data_dir` to shut down cleanly via
/// `POST /api/host/shutdown` (preferring `shutdownToken` from `runtime.json` so password-protected
/// daemons shut down without a session, falling back to an explicit human session cookie or
/// `attachToken` for older daemons) and waits up to `grace` for exit.
pub(crate) fn request_graceful_shutdown_with_cookie(
    data_dir: &Path,
    session_cookie: Option<&str>,
    grace: Duration,
) -> bool {
    let Some(record) = read_verified(data_dir) else {
        return !is_server_lock_held(data_dir);
    };
    let expected_id = record.server_id.as_deref();
    let sent = record
        .shutdown_token
        .as_deref()
        .is_some_and(|token| post_host_shutdown_with_token(record.port, token, expected_id))
        || session_cookie
            .filter(|c| !c.is_empty())
            .is_some_and(|cookie| post_host_shutdown(record.port, cookie, expected_id))
        || record
            .attach_token
            .as_deref()
            .is_some_and(|token| shutdown_loopback_server(record.port, token, expected_id));
    if !sent {
        return !data_dir.join(RUNTIME_FILE).exists() && !is_server_lock_held(data_dir);
    }
    wait_for_daemon_exit(data_dir, grace)
}

/// Asks an autonomous desktop `codenomad-rs` daemon for `data_dir` to shut down cleanly via
/// `POST /api/host/shutdown` and waits up to `grace` for `runtime.json` removal and `server.lock`
/// release. Returns `true` when no daemon remains active for `data_dir`.
pub(crate) fn request_graceful_shutdown(data_dir: &Path, grace: Duration) -> bool {
    request_graceful_shutdown_with_cookie(data_dir, None, grace)
}

fn wait_for_daemon_exit(data_dir: &Path, grace: Duration) -> bool {
    let runtime_path = data_dir.join(RUNTIME_FILE);
    let deadline = Instant::now() + grace;
    loop {
        if !runtime_path.exists() && !is_server_lock_held(data_dir) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn post_host_shutdown_with_token(
    port: u16,
    shutdown_token: &str,
    expected_server_id: Option<&str>,
) -> bool {
    if !valid_header_value(shutdown_token) {
        return false;
    }
    let Some(expected_header) = expected_server_header_line(expected_server_id) else {
        return false;
    };
    let shutdown_req = format!(
        "POST /api/host/shutdown HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Origin: http://127.0.0.1:{port}\r\n\
         {expected_header}\
         {SHUTDOWN_TOKEN_HEADER}: {shutdown_token}\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\r\n"
    );
    loopback_http_exchange(port, shutdown_req.as_bytes()).is_some_and(|res| http_status_ok(&res))
}

fn post_host_shutdown(port: u16, cookie_pair: &str, expected_server_id: Option<&str>) -> bool {
    if !valid_header_value(cookie_pair) {
        return false;
    }
    let Some(expected_header) = expected_server_header_line(expected_server_id) else {
        return false;
    };
    let shutdown_req = format!(
        "POST /api/host/shutdown HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Origin: http://127.0.0.1:{port}\r\n\
         {expected_header}\
         Cookie: {cookie_pair}\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\r\n"
    );
    loopback_http_exchange(port, shutdown_req.as_bytes()).is_some_and(|res| http_status_ok(&res))
}

fn shutdown_loopback_server(
    port: u16,
    attach_token: &str,
    expected_server_id: Option<&str>,
) -> bool {
    let Some((name, value)) = exchange_attach_token(port, attach_token, expected_server_id) else {
        return false;
    };
    post_host_shutdown(port, &format!("{name}={value}"), expected_server_id)
}

fn decode_http_body(response: &str) -> Option<String> {
    let (headers, raw_body) = response.split_once("\r\n\r\n")?;
    let chunked = headers.lines().skip(1).any(|line| {
        line.split_once(':').is_some_and(|(name, value)| {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && value.to_ascii_lowercase().contains("chunked")
        })
    });
    if !chunked {
        return Some(raw_body.to_owned());
    }
    let mut rest = raw_body.as_bytes();
    let mut out = Vec::new();
    loop {
        let crlf = rest.windows(2).position(|w| w == b"\r\n")?;
        let size_line = std::str::from_utf8(&rest[..crlf]).ok()?;
        let hex = size_line.split(';').next()?.trim();
        let size = usize::from_str_radix(hex, 16).ok()?;
        rest = &rest[crlf + 2..];
        if size == 0 {
            return String::from_utf8(out).ok();
        }
        let Some(end) = size.checked_add(2) else {
            return None;
        };
        if rest.len() < end || &rest[size..end] != b"\r\n" {
            return None;
        }
        out.extend_from_slice(&rest[..size]);
        rest = &rest[end..];
    }
}

fn loopback_http_exchange(port: u16, request: &[u8]) -> Option<String> {
    loopback_http_exchange_capped(port, request, MAX_HTTP_RESPONSE_BYTES)
}

fn loopback_http_exchange_capped(port: u16, request: &[u8], max_bytes: usize) -> Option<String> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, HTTP_TIMEOUT).ok()?;
    stream.set_read_timeout(Some(HTTP_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(HTTP_TIMEOUT)).ok()?;
    stream.write_all(request).ok()?;
    let mut buf = Vec::new();
    let _ = stream.take(max_bytes as u64).read_to_end(&mut buf);
    String::from_utf8(buf).ok()
}

fn http_status_ok(response: &str) -> bool {
    response
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .is_some_and(|code| code == "200")
}

fn extract_set_cookie(response: &str) -> Option<String> {
    let headers = response.split("\r\n\r\n").next()?;
    for line in headers.lines().skip(1) {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("set-cookie") {
            let pair = value.trim().split(';').next()?.trim();
            if pair.contains('=') && !pair.chars().any(char::is_control) {
                return Some(pair.to_owned());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "codenomad-runtime-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn read_verified_accepts_canonical_loopback_and_rejects_bad_records() {
        let dir = temp_dir("verify");
        let valid = serde_json::json!({
            "version": 1,
            "pid": 1234,
            "startId": "start-1",
            "url": "http://127.0.0.1:9899",
            "serverId": "srv-1",
            "serverVersion": "2.0.8",
            "cookieName": "codenomad_session",
            "attachToken": "secret-tok"
        });
        fs::write(dir.join(RUNTIME_FILE), serde_json::to_vec(&valid).unwrap()).unwrap();
        let rec = read_verified(&dir).unwrap();
        assert_eq!(rec.pid, 1234);
        assert_eq!(rec.port, 9899);
        assert_eq!(rec.server_id.as_deref(), Some("srv-1"));
        assert!(versions_match(&rec, "2.0.8"));
        assert!(versions_match(&rec, "v2.0.8"));
        assert!(!versions_match(&rec, "2.0.9"));

        let null_server_id = serde_json::json!({
            "version": 1,
            "pid": 1234,
            "startId": "start-1",
            "url": "http://127.0.0.1:9899",
            "serverId": null,
            "serverVersion": "2.0.8",
            "cookieName": "codenomad_session",
            "attachToken": null
        });
        fs::write(
            dir.join(RUNTIME_FILE),
            serde_json::to_vec(&null_server_id).unwrap(),
        )
        .unwrap();
        let rec_null = read_verified(&dir).unwrap();
        assert_eq!(rec_null.server_id, None);
        assert_eq!(rec_null.attach_token, None);

        for bad in [
            serde_json::json!({"version": 2, "pid": 1, "startId": "s", "url": "http://127.0.0.1:9899", "serverId": "a", "serverVersion": "1.0.0", "cookieName": "c"}),
            serde_json::json!({"version": 1, "pid": 1, "startId": "s", "url": "http://127.0.0.1:0", "serverId": "a", "serverVersion": "1.0.0", "cookieName": "c"}),
            serde_json::json!({"version": 1, "pid": 1, "startId": "s", "url": "http://127.0.0.1:09899", "serverId": "a", "serverVersion": "1.0.0", "cookieName": "c"}),
            serde_json::json!({"version": 1, "pid": 1, "startId": "s", "url": "http://localhost:9899", "serverId": "a", "serverVersion": "1.0.0", "cookieName": "c"}),
            serde_json::json!({"version": 1, "pid": 1, "startId": "s", "url": "http://127.0.0.1:9899/path", "serverId": "a", "serverVersion": "1.0.0", "cookieName": "c"}),
            serde_json::json!({"version": 1, "pid": 0, "startId": "s", "url": "http://127.0.0.1:9899", "serverId": "a", "serverVersion": "1.0.0", "cookieName": "c"}),
        ] {
            fs::write(dir.join(RUNTIME_FILE), serde_json::to_vec(&bad).unwrap()).unwrap();
            assert!(read_verified(&dir).is_none());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn graceful_shutdown_exchanges_token_calls_shutdown_and_waits_for_exit() {
        let dir = temp_dir("shutdown");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = serde_json::json!({
            "version": 1,
            "pid": std::process::id(),
            "startId": "start-2",
            "url": format!("http://127.0.0.1:{port}"),
            "serverId": "srv-2",
            "serverVersion": "2.0.8",
            "cookieName": "codenomad_session",
            "attachToken": "tok-graceful"
        });
        let runtime_path = dir.join(RUNTIME_FILE);
        fs::write(&runtime_path, serde_json::to_vec(&record).unwrap()).unwrap();

        let server_runtime = runtime_path.clone();
        let server = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            let mut req1 = [0u8; 1024];
            let n1 = s1.read(&mut req1).unwrap();
            let text1 = String::from_utf8_lossy(&req1[..n1]);
            assert!(text1.starts_with("POST /api/auth/token HTTP/1.1"));
            assert!(text1.contains(r#"{"token":"tok-graceful"}"#));
            s1.write_all(
                b"HTTP/1.1 200 OK\r\nSet-Cookie: codenomad_session=abc; HttpOnly\r\nContent-Length: 2\r\n\r\n{}",
            )
            .unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            let mut req2 = [0u8; 1024];
            let n2 = s2.read(&mut req2).unwrap();
            let text2 = String::from_utf8_lossy(&req2[..n2]);
            assert!(text2.starts_with("POST /api/host/shutdown HTTP/1.1"));
            assert!(text2.contains("Cookie: codenomad_session=abc"));
            s2.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .unwrap();
            let _ = fs::remove_file(&server_runtime);
        });

        assert!(request_graceful_shutdown(&dir, Duration::from_secs(2)));
        assert!(!runtime_path.exists());
        server.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_auth_status_verifies_expected_server_id_and_chunked_body() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let n = s1.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /api/auth/status HTTP/1.1"));
            assert!(req.contains("X-CodeNomad-Expected-Server-Id: srv-ok\r\n"));
            s1.write_all(
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n17\r\n{\"authenticated\":false}\r\n0\r\n\r\n",
            )
            .unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            let n2 = s2.read(&mut buf).unwrap();
            let req2 = String::from_utf8_lossy(&buf[..n2]);
            assert!(req2.contains("X-CodeNomad-Expected-Server-Id: srv-wrong\r\n"));
            s2.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        });

        assert!(probe_auth_status(port, Some("srv-ok")));
        assert!(!probe_auth_status(port, Some("srv-wrong")));
        server.join().unwrap();
    }

    #[test]
    fn probe_meta_server_id_sends_cookie_and_rejects_unauthorized() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            let mut buf = [0u8; 1024];
            let n = s1.read(&mut buf).unwrap();
            let req = String::from_utf8_lossy(&buf[..n]);
            assert!(req.starts_with("GET /api/meta HTTP/1.1"));
            assert!(req.contains("Cookie: codenomad_session=tok1\r\n"));
            s1.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 21\r\n\r\n{\"serverId\":\"srv-99\"}")
                .unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            let _ = s2.read(&mut buf).unwrap();
            s2.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
        });

        assert_eq!(
            probe_meta_server_id(port, "codenomad_session=tok1"),
            Some(Some("srv-99".to_owned()))
        );
        assert_eq!(probe_meta_server_id(port, "codenomad_session=bad"), None);
        server.join().unwrap();
    }

    #[test]
    fn decode_http_body_rejects_overflow_chunk_size() {
        let malformed = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\n";
        assert!(decode_http_body(malformed).is_none());
    }

    #[test]
    fn graceful_shutdown_uses_shutdown_token_without_cookie_or_attach_token() {
        let dir = temp_dir("shutdown-token");
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let record = serde_json::json!({
            "version": 1,
            "pid": std::process::id(),
            "startId": "start-pw-sd",
            "url": format!("http://127.0.0.1:{port}"),
            "serverId": "srv-pw-sd",
            "serverVersion": "2.0.8",
            "cookieName": "codenomad_session",
            "attachToken": null,
            "shutdownToken": "sd-secret-123"
        });
        let runtime_path = dir.join(RUNTIME_FILE);
        fs::write(&runtime_path, serde_json::to_vec(&record).unwrap()).unwrap();

        let server_runtime = runtime_path.clone();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut req = [0u8; 1024];
            let n = s.read(&mut req).unwrap();
            let text = String::from_utf8_lossy(&req[..n]);
            assert!(text.starts_with("POST /api/host/shutdown HTTP/1.1"));
            assert!(text.contains("X-CodeNomad-Expected-Server-Id: srv-pw-sd\r\n"));
            assert!(text.contains("X-CodeNomad-Shutdown-Token: sd-secret-123\r\n"));
            assert!(!text.contains("Cookie:"));
            s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .unwrap();
            let _ = fs::remove_file(&server_runtime);
        });

        assert!(request_graceful_shutdown(&dir, Duration::from_secs(2)));
        assert!(!runtime_path.exists());
        server.join().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }
}
