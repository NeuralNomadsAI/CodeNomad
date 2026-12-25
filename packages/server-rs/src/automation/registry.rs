//! `automation-bridges/`: one file per running server, written atomically and owner-only after pruning those of dead
//! ones. Its shape, a loopback URL and a token, is the one every CodeNomad version recognises.
use std::{
    fs,
    io::{self, Read},
    net::{Ipv4Addr, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};

use serde_json::{Value, json};

const MAX_FILES: usize = 4096;
const MAX_BYTES: u64 = 4 * 1024;
const PROBE: Duration = Duration::from_millis(500);

/// Removed on graceful shutdown.
pub struct Record {
    path: PathBuf,
    removed: bool,
}
impl Record {
    /// Removes the bridge registration with retries (1 initial + 3 retries at 250 ms backoff,
    /// matching TS `shutdown.ts:85-103`), keeping `removed = false` on failure so callers or
    /// `Drop` can still retry cleanup.
    pub fn remove(&mut self) -> io::Result<()> {
        if self.removed {
            return Ok(());
        }
        let mut last_err = None;
        for attempt in 0..4 {
            match fs::remove_file(&self.path) {
                Ok(()) => {
                    self.removed = true;
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    self.removed = true;
                    return Ok(());
                }
                Err(e) => {
                    last_err = Some(e);
                    if attempt < 3 {
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                }
            }
        }
        Err(last_err.unwrap())
    }
}
impl Drop for Record {
    fn drop(&mut self) {
        if !self.removed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

const PATH: &str = "/api/opencode-plugin/automation";

pub fn publish(dir: &Path, port: u16, token: &str) -> io::Result<Record> {
    let url = format!("http://127.0.0.1:{port}{PATH}");
    fs::create_dir_all(dir)?;
    prune(dir);
    let (started, pid) = (crate::shared::now_ms(), std::process::id());
    let target = dir.join(format!("{started}-{pid}-{}.json", &token[..12]));
    crate::auth::tls::write_private(&target, format!("{}\n", body(&url, token, pid, started)).as_bytes())?;
    Ok(Record { path: target, removed: false })
}

/// `plugins: false` marks a server that installs no plugin in OpenCode. An older one does not say it.
fn body(url: &str, token: &str, pid: u32, started: u64) -> Value {
    json!({ "version": 1, "url": url, "token": token, "pid": pid, "startedAt": started, "plugins": false })
}

/// `isProcessAlive`: out of range is absent, an unconfirmed probe stays alive.
fn alive(pid: u64) -> bool {
    (1..=0x7fff_ffff).contains(&pid) && !crate::memory::confirmed_absent(pid as i64)
}

/// `<startedAt>-<pid>-<token prefix>.json` (`REGISTRATION_NAME`).
fn name(file: &str) -> Option<(u64, u64)> {
    let mut parts = file.strip_suffix(".json")?.splitn(3, '-');
    let digits = |p: &&str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    let (started, pid) = (parts.next().filter(digits)?, parts.next().filter(digits)?);
    parts.next().filter(|t| !t.is_empty() && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)))?;
    Some((started.parse().unwrap_or(u64::MAX), pid.parse().unwrap_or(u64::MAX)))
}

/// `readRegistration`: the publisher's PID of a well-formed registration.
fn publisher(path: &Path) -> Option<u64> {
    registration(path).ok().flatten().map(|(pid, _)| pid)
}

/// The publisher's PID and the whole document of a well-formed registration; an error when the file cannot be read.
fn registration(path: &Path) -> io::Result<Option<(u64, Value)>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    Ok(parse(&bytes))
}

fn parse(bytes: &[u8]) -> Option<(u64, Value)> {
    let value: Value = serde_json::from_slice(bytes).ok().filter(|_| bytes.len() as u64 <= MAX_BYTES)?;
    let positive = |key: &str| value[key].as_u64().filter(|n| (1..=(1 << 53) - 1).contains(n));
    let url = reqwest::Url::parse(value["url"].as_str()?).ok()?;
    let valid = value["version"] == 1
        && value["token"].is_string()
        && positive("startedAt").is_some()
        && url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.path() == PATH;
    let pid = valid.then(|| positive("pid")).flatten()?;
    Some((pid, value))
}

/// Whether no other running server advertises a bridge. An unreadable or overfull registry does not say so.
pub fn alone(dir: &Path) -> bool {
    !another(dir, |_| true)
}

/// Whether a running server that works through a plugin in OpenCode advertises a bridge: CodeNomad 2.0.x or 1.x.
/// An unreadable or overfull registry counts as one.
pub fn older_runs(dir: &Path) -> bool {
    // After a crash, its registration stays and its process ID can belong to anything: the server also has to answer.
    another(dir, |registration| registration["plugins"] != false && answers(registration))
}

/// Whether something accepts a connection on the port of this registration.
fn answers(registration: &Value) -> bool {
    let url = registration["url"].as_str().and_then(|url| reqwest::Url::parse(url).ok());
    let port = url.and_then(|url| url.port_or_known_default());
    port.is_some_and(|port| TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, port).into(), PROBE).is_ok())
}

fn another(dir: &Path, counts: fn(&Value) -> bool) -> bool {
    const MOST: usize = 64;
    let own = u64::from(std::process::id());
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) => return err.kind() != io::ErrorKind::NotFound,
    };
    let registrations = entries
        .flatten()
        .filter_map(|entry| name(&entry.file_name().to_string_lossy()).map(|(started, _)| (started, entry.path())));
    let registrations: Vec<_> = registrations.take(MOST + 1).collect();
    // A process younger than its registration was given the ID of a server that is gone.
    let serving = |pid: u64, since: u64| alive(pid) && !crate::memory::started_after(pid as i64, since);
    registrations.len() > MOST
        || registrations.iter().any(|(since, path)| match registration(path) {
            Ok(found) => found.is_some_and(|(pid, value)| pid != own && serving(pid, *since) && counts(&value)),
            // It is there and says nothing.
            Err(err) => err.kind() != io::ErrorKind::NotFound,
        })
}

fn prune(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut files: Vec<_> = entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| name(&e.file_name().to_string_lossy()).map(|(started, pid)| (started, pid, e.path())))
        .collect();
    files.sort_by(|a, b| b.0.cmp(&a.0));
    files.truncate(MAX_FILES);
    for (_, pid, path) in files {
        if !alive(pid) || publisher(&path).is_some_and(|p| !alive(p)) {
            let _ = fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host's start times are compared with registration dates: a wrong epoch or unit would not be seen.
    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn a_process_is_younger_than_a_date_only_when_it_started_after_it() {
        let own = i64::from(std::process::id());
        let now = crate::shared::now_ms();
        assert!(crate::memory::started_after(own, now - 3_600_000));
        assert!(!crate::memory::started_after(own, now));
    }

    /// Taking its plugin out of OpenCode while a 2.0.7 server runs would cut its conversations off.
    #[test]
    fn a_running_older_server_is_seen() {
        let dir = crate::shared::test_dir("bridges-older");
        let mut command = std::process::Command::new(if cfg!(windows) { "ping" } else { "sleep" });
        command.args(if cfg!(windows) { &["-n", "30", "127.0.0.1"][..] } else { &["30"][..] });
        let mut older = command.stdout(std::process::Stdio::null()).spawn().unwrap();
        let (started, pid) = (crate::shared::now_ms(), older.id());
        // As CodeNomad 2.0.7 writes it, for its server alone and under its desktop application.
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let body = json!({ "version": 1, "url": format!("http://127.0.0.1:{port}{PATH}"), "token": "t", "pid": pid,
            "startedAt": started });
        fs::write(dir.join(format!("{started}-{pid}-abcdefghijkl.json")), format!("{body}\n")).unwrap();
        let running = (alone(&dir), older_runs(&dir));
        // Its registration left by a crash, its process ID given to another program: nothing answers.
        drop(listener);
        let stale = older_runs(&dir);
        older.kill().unwrap();
        older.wait().unwrap();
        drop(older);
        assert_eq!((running, stale), ((false, true), false));
        assert!(alone(&dir));
        // One that is there and cannot be read may be a running server.
        fs::create_dir(dir.join(format!("{started}-{pid}-unreadable00.json"))).unwrap();
        assert!(older_runs(&dir));
    }

    #[test]
    fn publication_prunes_dead_publishers_and_leaves_the_rest() {
        let dir = crate::shared::test_dir("bridges");
        let token = "A".repeat(43);
        let live = std::process::id();
        let url = |port: u16| format!("http://127.0.0.1:{port}{PATH}");
        let write = |file: &str, body: Value| fs::write(dir.join(file), body.to_string()).unwrap();
        let entry = |pid: u64| json!({ "version": 1, "url": url(1), "token": "t", "pid": pid, "startedAt": 1 });
        write("1-4294967295-dead.json", entry(live.into()));
        write(&format!("2-{live}-livename.json"), entry(4_294_967_295));
        write(&format!("3-{live}-kept.json"), entry(live.into()));
        write(
            &format!("4-{live}-foreign.json"),
            json!({ "version": 1, "url": "http://localhost:1/x", "pid": 4_294_967_295u64 }),
        );
        write("notes.txt", json!({}));
        let record = publish(&dir, 4567, &token).unwrap();
        let mut names: Vec<String> =
            fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        let published = names.iter().find(|n| n.ends_with(&format!("-{live}-AAAAAAAAAAAA.json"))).unwrap().clone();
        let mut expected =
            [format!("3-{live}-kept.json"), format!("4-{live}-foreign.json"), published.clone(), "notes.txt".into()];
        expected.sort();
        assert_eq!(names, expected);
        let text = fs::read_to_string(dir.join(&published)).unwrap();
        assert!(text.ends_with("}\n"));
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["url"], url(4567));
        // What tells this server from one that works through a plugin.
        assert_eq!(value["plugins"], false);
        assert_eq!(
            (value["version"].clone(), value["token"].clone(), value["pid"].clone()),
            (json!(1), json!(token), json!(live))
        );
        assert!(published.starts_with(&format!("{}-", value["startedAt"])));
        assert_eq!(publisher(&dir.join(&published)), Some(live.into()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dir.join(&published)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        drop(record);
        assert!(!dir.join(&published).exists());
        assert!(fs::read_dir(&dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
        assert_eq!(name("12-34-ab_C-d.json"), Some((12, 34)));
        assert_eq!(
            [name("12-34-.json"), name("x-34-a.json"), name("12-34-a.json.tmp"), name("12-34-a!b.json")],
            [None; 4]
        );
    }
}
