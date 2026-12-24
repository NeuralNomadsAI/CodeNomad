//! Graceful desktop daemon shutdown and owned login-start cleanup for Windows install/uninstall.
//!
//! Never touches OpenCode (`opencode.exe`), a Scheduled Task whose description does not match
//! CodeNomad's own login-start definitions, or another installation's server task.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::UI::Shell::CommandLineToArgvW;
use windows::core::PCWSTR;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const MAX_RUNTIME_BYTES: u64 = 8 * 1024;
const MAX_HTTP_RESPONSE_BYTES: usize = 16 * 1024;
const HTTP_TIMEOUT: Duration = Duration::from_secs(2);
const EXPECTED_SERVER_HEADER: &str = "X-CodeNomad-Expected-Server-Id";

pub(crate) const SERVER_EXE: &str = "codenomad-rs.exe";

struct LoginSpec {
    task_name: &'static str,
    description: &'static str,
    launcher_dir: &'static str,
    launcher_name: &'static str,
}

const SERVER_LOGIN_SPEC: LoginSpec = LoginSpec {
    task_name: "CodeNomad-Server-Login",
    description: "CodeNomad: start CodeNomad server at login",
    launcher_dir: "CodeNomadServerLogin",
    launcher_name: "server-login-launcher.exe",
};

const OPENCODE_LOGIN_SPEC: LoginSpec = LoginSpec {
    task_name: "CodeNomad-OpenCode-Login",
    description: "CodeNomad: start OpenCode at login",
    launcher_dir: "CodeNomadOpenCodeLogin",
    launcher_name: "opencode-login-launcher.exe",
};

#[derive(Debug, PartialEq, Eq)]
struct RuntimeRecord {
    pid: u32,
    port: u16,
    server_id: Option<String>,
    attach_token: Option<String>,
}

/// Best-effort graceful shutdown for any `codenomad-rs.exe` listed in `running_pids` that
/// published a verified loopback `runtime.json`, through its `attachToken`.
pub(crate) fn request_graceful_shutdown(running_pids: &[u32]) {
    if running_pids.is_empty() {
        return;
    }
    for dir in candidate_data_dirs() {
        let Some(record) = read_runtime_record(&dir) else {
            continue;
        };
        if !running_pids.contains(&record.pid) {
            continue;
        }
        let expected_id = record.server_id.as_deref();
        if let Some(token) = &record.attach_token {
            let _ = shutdown_loopback_server(record.port, token, expected_id);
        }
    }
}

/// Removes the Windows login-start Scheduled Tasks and helper launchers during uninstall: the server
/// ones that start the install at `root`, and the OpenCode one. Never touches foreign tasks or
/// OpenCode itself.
pub(crate) fn remove_owned_login_tasks(root: &Path) -> Vec<String> {
    let mut done = Vec::new();
    for task in owned_server_tasks(root) {
        let launcher = close_launcher(&SERVER_LOGIN_SPEC, &task);
        // The name passed `owned_server_task`: nothing in it to quote, and no wildcard.
        if powershell(&format!(
            "Unregister-ScheduledTask -TaskPath '\\' -TaskName '{task}' -Confirm:$false"
        ))
        .is_none()
        {
            continue;
        }
        done.push(format!("removed scheduled task {task}"));
        if let Some(launcher) = launcher
            && remove_launcher_in(&launcher)
        {
            done.push(format!("removed {}", launcher.display()));
        }
    }
    let spec = &OPENCODE_LOGIN_SPEC;
    let launcher = close_launcher(spec, spec.task_name);
    if remove_scheduled_task_if_owned(spec.task_name, spec.description) {
        done.push(format!("removed scheduled task {}", spec.task_name));
    }
    if let Some(launcher) = launcher
        && remove_launcher_in(&launcher)
    {
        done.push(format!("removed {}", launcher.display()));
    }
    done
}

/// Closes the launcher of `task`, one of `spec`'s, and returns its path.
fn close_launcher(spec: &LoginSpec, task: &str) -> Option<PathBuf> {
    let suffix = task.strip_prefix(spec.task_name)?;
    let launcher = launcher_path(spec)?;
    let stem = launcher.file_stem()?.to_str()?;
    let launcher = launcher.with_file_name(format!("{stem}{suffix}.exe"));
    if launcher.is_file() {
        let _ = crate::process::close_executable(&launcher, Duration::from_secs(2));
    }
    Some(launcher)
}

/// The names of the server login tasks that start the install at `root`.
fn owned_server_tasks(root: &Path) -> Vec<String> {
    // The arguments travel as hexadecimal UTF-8, whatever the console's code page.
    let script = format!(
        "try {{ $all=Get-ScheduledTask -TaskPath '\\' -TaskName '{}*' -ErrorAction Stop }} \
         catch {{ exit 0 }};\
         foreach ($t in $all) {{ $a=''; \
           if ($t.Actions -and $t.Actions.Count -gt 0) {{ $a=[string]$t.Actions[0].Arguments }}; \
           $hex=[BitConverter]::ToString([Text.Encoding]::UTF8.GetBytes($a)).Replace('-',''); \
           Write-Output ($hex + ' ' + $t.TaskName + [char]9 + $t.Description) }}",
        SERVER_LOGIN_SPEC.task_name
    );
    powershell(&script)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| {
            let (hex, rest) = line.split_once(' ')?;
            let (name, description) = rest.split_once('\t')?;
            let arguments = decode_hex(hex)?;
            owned_server_task(name, description, &arguments, root).then(|| name.to_owned())
        })
        .collect()
}

fn decode_hex(hex: &str) -> Option<String> {
    let bytes = hex
        .as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok())
        .collect::<Option<Vec<_>>>()?;
    String::from_utf8(bytes).ok()
}

/// Whether this task is a server login entry of the install at `root`: CodeNomad's name, alone or
/// with a configuration folder's 16 lowercase hexadecimal digits, its description, and a launcher
/// command that starts a program under `root`.
fn owned_server_task(name: &str, description: &str, arguments: &str, root: &Path) -> bool {
    let named = name
        .strip_prefix(SERVER_LOGIN_SPEC.task_name)
        .is_some_and(is_folder_suffix);
    let prefix = format!(
        "{}\\",
        crate::root::real_plain(root)
            .trim_end_matches('\\')
            .to_lowercase()
    );
    named
        && description == SERVER_LOGIN_SPEC.description
        && launched_program(arguments).is_some_and(|program| {
            crate::root::real_plain(&program)
                .to_lowercase()
                .starts_with(&prefix)
        })
}

/// Whether `program`, as `process.rs` reads it, is one of this user's server login launchers.
pub(crate) fn is_server_launcher(program: &str) -> bool {
    launcher_path(&SERVER_LOGIN_SPEC).is_some_and(|default| {
        named_as_launcher(program, &crate::root::real_plain(&default).to_lowercase())
    })
}

/// Whether `program` is `default`, or another configuration folder's launcher beside it. One
/// replaced while it runs is renamed `<name>.old.<id>`, and Windows reports that name.
fn named_as_launcher(program: &str, default: &str) -> bool {
    let program = match program.rsplit_once(".old.") {
        Some((name, id)) if !id.contains('\\') => name,
        _ => program,
    };
    default
        .strip_suffix(".exe")
        .and_then(|stem| program.strip_prefix(stem))
        .and_then(|rest| rest.strip_suffix(".exe"))
        .is_some_and(is_folder_suffix)
}

/// What follows the default entry's name: nothing for the default configuration folder, else `-`
/// and the folder's 16 lowercase hexadecimal digits.
fn is_folder_suffix(rest: &str) -> bool {
    rest.is_empty()
        || rest.strip_prefix('-').is_some_and(|hex| {
            hex.len() == 16 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
}

/// The program in a launcher's arguments: `[--supervise [--env NAME=VALUE]...] -- program ...`.
fn launched_program(arguments: &str) -> Option<PathBuf> {
    let mut words = split_arguments(arguments)?.into_iter();
    let mut word = words.next()?;
    if word == "--supervise" {
        word = words.next()?;
        while word == "--env" {
            words.next()?;
            word = words.next()?;
        }
    }
    if word != "--" {
        return None;
    }
    let program = PathBuf::from(words.next()?);
    program.is_absolute().then_some(program)
}

/// Splits a command line's arguments as Windows does for the launcher.
fn split_arguments(arguments: &str) -> Option<Vec<String>> {
    // The program name Windows reads first follows other quoting rules: give it a plain one.
    let line: Vec<u16> = format!("launcher {arguments}")
        .encode_utf16()
        .chain([0])
        .collect();
    let mut count = 0;
    // SAFETY: a terminated string that outlives the call.
    let words = unsafe { CommandLineToArgvW(PCWSTR(line.as_ptr()), &mut count) };
    if words.is_null() {
        return None;
    }
    // SAFETY: Windows returned `count` terminated strings in one block, freed once, after use.
    unsafe {
        let result = std::slice::from_raw_parts(words, usize::try_from(count).unwrap_or(0))
            .iter()
            .skip(1)
            .map(|word| word.to_string().ok())
            .collect();
        LocalFree(Some(HLOCAL(words.cast())));
        result
    }
}

fn candidate_data_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(config) = std::env::var_os("CLI_CONFIG") {
        let path = PathBuf::from(config);
        if path.is_absolute() {
            let is_config_file = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("yaml")
                        || ext.eq_ignore_ascii_case("yml")
                        || ext.eq_ignore_ascii_case("json")
                });
            let data_dir = if is_config_file {
                path.parent().map(Path::to_path_buf)
            } else {
                Some(path)
            };
            if let Some(dir) = data_dir {
                dirs.push(dir);
            }
        }
    }
    if let Some(home) = crate::folders::profile() {
        let default_dir = home.join(".config").join("codenomad");
        if !dirs.iter().any(|d| crate::same_path(d, &default_dir)) {
            dirs.push(default_dir);
        }
    }
    dirs
}

fn launcher_path(spec: &LoginSpec) -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())?;
    Some(local.join(spec.launcher_dir).join(spec.launcher_name))
}

fn is_reparse_or_link(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink() || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn remove_launcher_in(launcher: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(launcher) else {
        return false;
    };
    if is_reparse_or_link(&meta) || !meta.is_file() {
        return false;
    }
    let removed = std::fs::remove_file(launcher).is_ok();
    if let Some(dir) = launcher.parent()
        && let Ok(dir_meta) = std::fs::symlink_metadata(dir)
        && dir_meta.is_dir()
        && !is_reparse_or_link(&dir_meta)
    {
        let backup_prefix = launcher
            .file_name()
            .and_then(|n| n.to_str())
            .map(|name| format!("{name}.old."));
        // Also clean up any `.old.*` backup launchers left by in-place updates.
        if let Some(prefix) = backup_prefix.as_deref()
            && let Ok(entries) = std::fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                let path = entry.path();
                if entry.file_name().to_string_lossy().starts_with(prefix)
                    && let Ok(m) = std::fs::symlink_metadata(&path)
                    && m.is_file()
                    && !is_reparse_or_link(&m)
                {
                    let _ = std::fs::remove_file(&path);
                }
            }
        }
        let _ = std::fs::remove_dir(dir);
    }
    removed
}

fn remove_scheduled_task_if_owned(task_name: &str, description: &str) -> bool {
    let script = format!(
        "try {{ $all=Get-ScheduledTask -TaskPath '\\' -TaskName '{task_name}*' -ErrorAction Stop }} \
         catch {{ exit 0 }};\
         foreach ($t in $all) {{ if ($t.Description -ceq '{description}') {{ \
           Unregister-ScheduledTask -TaskPath '\\' -TaskName $t.TaskName -Confirm:$false; \
           Write-Output 'removed' \
         }} }}"
    );
    powershell(&script).is_some_and(|out| out.contains("removed"))
}

/// Runs `script` with the ScheduledTasks module; its output, or `None` when it failed.
fn powershell(script: &str) -> Option<String> {
    let system =
        std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
    let root = system.join(r"System32\WindowsPowerShell\v1.0");
    let powershell = root.join("powershell.exe");
    let modules = root.join("Modules");
    let module = modules.join(r"ScheduledTasks\ScheduledTasks.psd1");
    let script = format!(
        "$ErrorActionPreference='Stop';$ProgressPreference='SilentlyContinue';\
         Import-Module '{}';{script}",
        module.to_string_lossy().replace('\'', "''")
    );
    let output = Command::new(powershell)
        .env("PSModulePath", &modules)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

fn read_runtime_record(data_dir: &Path) -> Option<RuntimeRecord> {
    let path = data_dir.join("runtime.json");
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || is_reparse_or_link(&meta) || meta.len() > MAX_RUNTIME_BYTES {
        return None;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&path)
        .ok()?;
    let opened = file.metadata().ok()?;
    if !opened.is_file() || is_reparse_or_link(&opened) || opened.len() > MAX_RUNTIME_BYTES {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_RUNTIME_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > MAX_RUNTIME_BYTES {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    parse_runtime_record(&text)
}

fn parse_runtime_record(text: &str) -> Option<RuntimeRecord> {
    if extract_json_u64(text, "version") != Some(1) {
        return None;
    }
    let pid = u32::try_from(extract_json_u64(text, "pid")?)
        .ok()
        .filter(|&p| p != 0)?;
    let url = extract_json_string(text, "url")?;
    let port = parse_canonical_loopback_port(&url)?;
    let server_id = extract_json_string(text, "serverId").filter(|s| !s.is_empty());
    let attach_token = extract_json_string(text, "attachToken").filter(|t| !t.is_empty());
    Some(RuntimeRecord {
        pid,
        port,
        server_id,
        attach_token,
    })
}

fn parse_canonical_loopback_port(url: &str) -> Option<u16> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    if rest.is_empty() || rest.starts_with('0') || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse::<u16>().ok().filter(|&port| port != 0)
}

fn find_json_field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("\"{key}\"");
    let mut rest = text;
    while let Some(pos) = rest.find(&needle) {
        let after = rest[pos + needle.len()..].trim_start();
        if let Some(value) = after.strip_prefix(':') {
            return Some(value.trim_start());
        }
        rest = &rest[pos + needle.len()..];
    }
    None
}

fn extract_json_u64(text: &str, key: &str) -> Option<u64> {
    let value = find_json_field(text, key)?;
    let end = value
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(value.len());
    if end == 0 {
        return None;
    }
    if let Some(next) = value[end..].chars().next()
        && !matches!(next, ',' | '}' | ' ' | '\t' | '\r' | '\n')
    {
        return None;
    }
    value[..end].parse().ok()
}

fn extract_json_string(text: &str, key: &str) -> Option<String> {
    let value = find_json_field(text, key)?;
    let rest = value.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                '/' => out.push('/'),
                _ => return None,
            },
            c if c.is_control() => return None,
            c => out.push(c),
        }
    }
    None
}

fn valid_header_value(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(char::is_control)
}

fn expected_server_header_line(expected_server_id: Option<&str>) -> Option<String> {
    match expected_server_id {
        None => Some(String::new()),
        Some(id) if valid_header_value(id) => Some(format!("{EXPECTED_SERVER_HEADER}: {id}\r\n")),
        Some(_) => None,
    }
}

fn shutdown_loopback_server(
    port: u16,
    attach_token: &str,
    expected_server_id: Option<&str>,
) -> bool {
    if attach_token.is_empty()
        || attach_token
            .bytes()
            .any(|b| b <= 0x20 || b == b'"' || b == b'\\')
    {
        return false;
    }
    let Some(expected_header) = expected_server_header_line(expected_server_id) else {
        return false;
    };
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
    let Some(auth_res) = loopback_http_exchange(port, auth_req.as_bytes()) else {
        return false;
    };
    if !http_status_ok(&auth_res) {
        return false;
    }
    let Some(cookie) = extract_set_cookie(&auth_res) else {
        return false;
    };
    let shutdown_req = format!(
        "POST /api/host/shutdown HTTP/1.1\r\n\
         Host: 127.0.0.1:{port}\r\n\
         Origin: http://127.0.0.1:{port}\r\n\
         {expected_header}\
         Cookie: {cookie}\r\n\
         Content-Length: 0\r\n\
         Connection: close\r\n\r\n"
    );
    loopback_http_exchange(port, shutdown_req.as_bytes()).is_some_and(|res| http_status_ok(&res))
}

fn loopback_http_exchange(port: u16, request: &[u8]) -> Option<String> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, HTTP_TIMEOUT).ok()?;
    stream.set_read_timeout(Some(HTTP_TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(HTTP_TIMEOUT)).ok()?;
    stream.write_all(request).ok()?;
    let mut buf = Vec::new();
    let _ = stream
        .take(MAX_HTTP_RESPONSE_BYTES as u64)
        .read_to_end(&mut buf);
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
            if pair.contains('=') && !pair.chars().any(|c| c.is_control()) {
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

    #[test]
    fn parses_verified_loopback_runtime_records_and_rejects_invalid_ones() {
        let valid = r#"{"version":1,"pid":4242,"startId":"s1","url":"http://127.0.0.1:9899","serverId":"srv","serverVersion":"2.0.8","cookieName":"codenomad_session","attachToken":"abc123"}"#;
        assert_eq!(
            parse_runtime_record(valid),
            Some(RuntimeRecord {
                pid: 4242,
                port: 9899,
                server_id: Some("srv".into()),
                attach_token: Some("abc123".into()),
            })
        );
        let without_token = r#"{"version":1,"pid":4242,"startId":"s1","url":"http://127.0.0.1:9899","serverId":"srv","serverVersion":"2.0.8","cookieName":"codenomad_session","attachToken":null}"#;
        assert_eq!(
            parse_runtime_record(without_token),
            Some(RuntimeRecord {
                pid: 4242,
                port: 9899,
                server_id: Some("srv".into()),
                attach_token: None,
            })
        );
        // Rejects non-loopback host, port 0, path suffix, wrong version, and pid 0.
        assert!(
            parse_runtime_record(r#"{"version":1,"pid":1,"url":"http://192.168.1.2:9899"}"#)
                .is_none()
        );
        assert!(
            parse_runtime_record(r#"{"version":1,"pid":1,"url":"http://127.0.0.1:0"}"#).is_none()
        );
        assert!(
            parse_runtime_record(r#"{"version":1,"pid":1,"url":"http://127.0.0.1:9899/extra"}"#)
                .is_none()
        );
        assert!(
            parse_runtime_record(r#"{"version":2,"pid":1,"url":"http://127.0.0.1:9899"}"#)
                .is_none()
        );
        assert!(
            parse_runtime_record(r#"{"version":1,"pid":0,"url":"http://127.0.0.1:9899"}"#)
                .is_none()
        );
    }

    #[test]
    fn loopback_shutdown_exchanges_attach_token_and_posts_shutdown() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut s1, _) = listener.accept().unwrap();
            let mut req1 = [0u8; 1024];
            let n1 = s1.read(&mut req1).unwrap();
            let text1 = String::from_utf8_lossy(&req1[..n1]);
            assert!(text1.starts_with("POST /api/auth/token HTTP/1.1"));
            assert!(text1.contains(r#"{"token":"tok-xyz"}"#));
            s1.write_all(
                b"HTTP/1.1 200 OK\r\nSet-Cookie: codenomad_session=sess1; HttpOnly\r\nContent-Length: 2\r\n\r\n{}",
            )
            .unwrap();
            drop(s1);

            let (mut s2, _) = listener.accept().unwrap();
            let mut req2 = [0u8; 1024];
            let n2 = s2.read(&mut req2).unwrap();
            let text2 = String::from_utf8_lossy(&req2[..n2]);
            assert!(text2.starts_with("POST /api/host/shutdown HTTP/1.1"));
            assert!(text2.contains("Cookie: codenomad_session=sess1"));
            s2.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}")
                .unwrap();
        });
        assert!(shutdown_loopback_server(port, "tok-xyz", None));
        server.join().unwrap();
    }

    #[test]
    fn only_the_server_tasks_that_start_this_install_are_owned() {
        let root = Path::new(r"C:\Users\Élodie Test\Programs\CodeNomad");
        let own =
            r#"--supervise -- "C:\Users\Élodie Test\Programs\CodeNomad\codenomad-rs.exe" serve"#;
        let named = r#"--supervise --env "CLI_CONFIG=D:\a b\config.yaml" -- "c:\users\élodie test\programs\codenomad\codenomad-rs.exe" serve"#;
        let other = r#"--supervise -- "D:\Portable\codenomad-rs.exe" serve"#;
        let sibling =
            r#"--supervise -- "C:\Users\Élodie Test\Programs\CodeNomad 2\codenomad-rs.exe" serve"#;
        let task = "CodeNomad-Server-Login";
        let folder = "CodeNomad-Server-Login-0123456789abcdef";
        let owned = |name: &str, arguments: &str| {
            owned_server_task(name, SERVER_LOGIN_SPEC.description, arguments, root)
        };
        assert!(owned(task, own));
        assert!(owned(folder, named));
        assert!(!owned(task, other));
        assert!(!owned(task, sibling));
        for unreadable in [
            "",
            "--supervise --",
            r#"--supervise -- relative.exe"#,
            "--env x",
        ] {
            assert!(!owned(task, unreadable), "{unreadable}");
        }
        for unrelated in [
            "CodeNomad-Server-Login-Test",
            "CodeNomad-Server-Login-0123456789ABCDEF",
            "CodeNomad-Server-Login2",
            "CodeNomad-OpenCode-Login",
        ] {
            assert!(!owned(unrelated, own), "{unrelated}");
        }
        assert!(!owned_server_task(task, "foreign", own, root));
    }

    #[test]
    fn a_server_launcher_is_known_by_its_folder_and_name() {
        let beside = |name: &str| format!(r"c:\users\é x\codenomadserverlogin\{name}");
        let default = beside("server-login-launcher.exe");
        assert!(named_as_launcher(&default, &default));
        let folder = beside("server-login-launcher-0123456789abcdef.exe");
        assert!(named_as_launcher(&folder, &default));
        assert!(named_as_launcher(
            &format!("{folder}.old.1f0c-2b"),
            &default
        ));
        for other in [
            beside("server-login-launcher-test.exe"),
            beside("server-login-launcher-0123456789abcde.exe"),
            beside(r"server-login-launcher\x.exe"),
            beside(r"server-login-launcher.exe.old.1\x.exe"),
            beside("opencode-login-launcher.exe"),
            r"d:\portable\server-login-launcher.exe".into(),
        ] {
            assert!(!named_as_launcher(&other, &default), "{other}");
        }
    }

    #[test]
    fn remove_launcher_in_cleans_file_stale_backups_and_empty_dir() {
        let root =
            std::env::temp_dir().join(format!("codenomad-win-launcher-{}", std::process::id()));
        let dir = root.join("CodeNomadServerLogin");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&dir).unwrap();
        let launcher = dir.join("server-login-launcher.exe");
        let stale = dir.join("server-login-launcher.exe.old.1234");
        std::fs::write(&launcher, b"exe").unwrap();
        std::fs::write(&stale, b"old").unwrap();

        assert!(remove_launcher_in(&launcher));
        assert!(!launcher.exists());
        assert!(!stale.exists());
        assert!(!dir.exists());
        let _ = std::fs::remove_dir_all(&root);
    }
}
