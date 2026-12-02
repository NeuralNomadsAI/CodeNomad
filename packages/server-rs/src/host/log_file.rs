//! Timestamped server log file (`log-file.ts` / `logger.ts`): appends synchronously to
//! `<config_dir>/logs/server.log` by default, rotates to `server.previous.log` at 5 MiB,
//! and abandons silently when the file cannot be opened or written.
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Mutex,
};

use chrono::{DateTime, SecondsFormat, Utc};

/// The current file and the previous one together stay below twice this size.
pub const LOG_FILE_MAX_BYTES: u64 = 5 * 1024 * 1024;

static GLOBAL: Mutex<Option<ServerLog>> = Mutex::new(None);

/// Resolved log destination from `--log-destination` / `CLI_LOG_DESTINATION`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Destination {
    /// Default: `<config_dir>/logs/server.log`, alongside normal stdout/stderr behavior.
    Default(PathBuf),
    /// Explicit `--log-destination <path>` / `CLI_LOG_DESTINATION=<path>`: replaces the default file.
    File(PathBuf),
    /// Explicit `--log-destination stdout` / `CLI_LOG_DESTINATION=stdout`: log file disabled.
    Stdout,
}

impl Destination {
    /// Target file path, or `None` when file logging is disabled (`stdout`).
    pub fn file_path(&self) -> Option<&Path> {
        match self {
            Self::Default(path) | Self::File(path) => Some(path),
            Self::Stdout => None,
        }
    }
}

/// Minimum severity recorded to the server log file (`--log-level` / `CLI_LOG_LEVEL`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Trace = 10,
    Debug = 20,
    Info = 30,
    Warn = 40,
    Error = 50,
}

impl Level {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
            Some("trace") => Self::Trace,
            Some("debug") => Self::Debug,
            Some("warn" | "warning") => Self::Warn,
            Some("error" | "fatal") => Self::Error,
            _ => Self::Info,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

/// Where the server keeps its own log, beside its configuration.
pub fn server_log_file(config_dir: &Path) -> PathBuf {
    config_dir.join("logs").join("server.log")
}

/// The file a full log moves to: `server.log` -> `server.previous.log`.
pub fn previous_log_file(file: &Path) -> PathBuf {
    let mut name = file.file_stem().map(OsString::from).unwrap_or_default();
    name.push(".previous");
    if let Some(ext) = file.extension() {
        name.push(".");
        name.push(ext);
    }
    file.with_file_name(name)
}

/// Resolves `--log-destination` / `CLI_LOG_DESTINATION` relative to `config_dir`.
/// Unset or blank uses `<config_dir>/logs/server.log`; `"stdout"` disables the file;
/// any other path writes to that explicit file instead.
pub fn resolve_destination(raw: Option<&OsStr>, config_dir: &Path) -> Destination {
    let Some(raw) = raw else {
        return Destination::Default(server_log_file(config_dir));
    };
    if let Some(text) = raw.to_str() {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Destination::Default(server_log_file(config_dir));
        }
        if trimmed.eq_ignore_ascii_case("stdout") {
            return Destination::Stdout;
        }
    }
    Destination::File(PathBuf::from(raw))
}

/// Formats one timestamped log line matching the Node backend (`ISO-8601Z [LEVEL] [component] msg`).
pub fn format_line(timestamp: DateTime<Utc>, level: Level, component: &str, message: &str) -> String {
    let ts = timestamp.to_rfc3339_opts(SecondsFormat::Millis, true);
    let body = message.trim_end_matches(['\r', '\n']);
    format!("{ts} [{}] [{component}] {body}\n", level.label())
}

/// Synchronous, size-rotating log file. Logging never fails its caller: a file that cannot be
/// opened or written stops being written.
pub struct LogFile {
    path: PathBuf,
    max_bytes: u64,
    file: Option<File>,
    size: u64,
    failed: bool,
}

impl LogFile {
    pub fn open(path: PathBuf) -> Self {
        Self::with_max_bytes(path, LOG_FILE_MAX_BYTES)
    }

    pub fn with_max_bytes(path: PathBuf, max_bytes: u64) -> Self {
        Self { path, max_bytes, file: None, size: 0, failed: false }
    }

    fn ensure_open(&mut self) -> io::Result<()> {
        if self.file.is_some() {
            return Ok(());
        }
        if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&self.path)?;
        self.size = file.metadata()?.len();
        self.file = Some(file);
        Ok(())
    }

    fn rotate(&mut self) -> io::Result<()> {
        // Close our handle first so Windows permits replacing the previous file.
        self.file = None;
        // Another backend may hold either file open: keep appending and retry a file later.
        let _ = fs::rename(&self.path, previous_log_file(&self.path));
        self.ensure_open()?;
        if self.size >= self.max_bytes {
            self.size = 0;
        }
        Ok(())
    }

    /// Appends `line` synchronously, rotating before writing once `size >= max_bytes`.
    pub fn write_raw(&mut self, line: &str) {
        if self.failed {
            return;
        }
        let result = (|| -> io::Result<()> {
            self.ensure_open()?;
            if self.size >= self.max_bytes {
                self.rotate()?;
            }
            if let Some(file) = self.file.as_mut() {
                file.write_all(line.as_bytes())?;
                self.size = self.size.saturating_add(line.len() as u64);
            }
            Ok(())
        })();
        if result.is_err() {
            self.file = None;
            self.failed = true;
        }
    }
}

/// Level-filtered timestamped server logger backed by an optional [`LogFile`].
pub struct ServerLog {
    level: Level,
    file: Option<LogFile>,
}

impl ServerLog {
    pub fn new(destination: &Destination, level: Level) -> Self {
        let file = destination.file_path().map(|path| LogFile::open(path.to_path_buf()));
        Self { level, file }
    }

    pub fn log(&mut self, level: Level, component: &str, message: &str) {
        if level < self.level {
            return;
        }
        let Some(file) = self.file.as_mut() else {
            return;
        };
        let line = format_line(Utc::now(), level, component, message);
        file.write_raw(&line);
    }
}

/// Initializes the process-wide server log from `launch` and records startup.
pub fn init(launch: &super::Launch) {
    let mut logger = ServerLog::new(&launch.log_destination, launch.log_level);
    let host = launch.https.as_ref().map_or(launch.http.ip, |https| https.bind.ip);
    logger.log(
        Level::Info,
        "app",
        &format!("Starting CodeNomad CLI server host={host} root={}", launch.root.display()),
    );
    if launch.auth.skip {
        logger.log(
            Level::Warn,
            "app",
            "DANGEROUS: internal authentication is disabled (--dangerously-skip-auth / CODENOMAD_SKIP_AUTH).",
        );
    }
    *GLOBAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(logger);
}

pub fn log(level: Level, component: &str, message: &str) {
    // Format outside the mutex so timestamping never holds the lock.
    let line = format_line(Utc::now(), level, component, message);
    let mut guard = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let Some(logger) = guard.as_mut() else {
        return;
    };
    if level < logger.level {
        return;
    }
    if let Some(file) = logger.file.as_mut() {
        file.write_raw(&line);
    }
}

pub fn info(component: &str, message: &str) {
    log(Level::Info, component, message);
}

pub fn error(component: &str, message: &str) {
    log(Level::Error, component, message);
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;

    #[test]
    fn destinations_resolve_default_explicit_file_and_stdout() {
        let config_dir = Path::new("/cfg/codenomad");
        assert_eq!(resolve_destination(None, config_dir), Destination::Default(config_dir.join("logs/server.log")));
        assert_eq!(
            resolve_destination(Some(OsStr::new("")), config_dir),
            Destination::Default(config_dir.join("logs/server.log"))
        );
        assert_eq!(
            resolve_destination(Some(OsStr::new("   ")), config_dir),
            Destination::Default(config_dir.join("logs/server.log"))
        );
        assert_eq!(resolve_destination(Some(OsStr::new("stdout")), config_dir), Destination::Stdout);
        assert_eq!(resolve_destination(Some(OsStr::new(" STDOUT ")), config_dir), Destination::Stdout);
        assert_eq!(
            resolve_destination(Some(OsStr::new("/var/log/custom.log")), config_dir),
            Destination::File(PathBuf::from("/var/log/custom.log"))
        );
        assert_eq!(Destination::Stdout.file_path(), None);
        assert_eq!(
            previous_log_file(Path::new("/cfg/logs/server.log")),
            PathBuf::from("/cfg/logs/server.previous.log")
        );
        assert_eq!(previous_log_file(Path::new("/cfg/logs/server")), PathBuf::from("/cfg/logs/server.previous"));
        assert_eq!(previous_log_file(Path::new("/cfg/logs/.log")), PathBuf::from("/cfg/logs/.log.previous"));
    }

    #[test]
    fn server_log_writes_timestamped_entries_and_respects_stdout_disabled_and_level() {
        let dir = crate::shared::test_dir("log-timestamp");
        let dest = resolve_destination(None, &dir);
        let mut logger = ServerLog::new(&dest, Level::Info);
        logger.log(Level::Debug, "http", "filtered out");
        logger.log(Level::Info, "http", "Mission plugin snapshot is unavailable workspaceId=w1");
        logger.log(Level::Error, "app", "Shutdown incomplete");

        let content = fs::read_to_string(server_log_file(&dir)).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 2, "{content}");
        let info_re = Regex::new(
            r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z \[INFO\] \[http\] Mission plugin snapshot is unavailable workspaceId=w1$",
        )
        .unwrap();
        let err_re =
            Regex::new(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z \[ERROR\] \[app\] Shutdown incomplete$").unwrap();
        assert!(info_re.is_match(lines[0]), "unexpected info line: {}", lines[0]);
        assert!(err_re.is_match(lines[1]), "unexpected error line: {}", lines[1]);

        let disabled_dir = crate::shared::test_dir("log-stdout-disabled");
        let mut stdout_only = ServerLog::new(&Destination::Stdout, Level::Trace);
        stdout_only.log(Level::Info, "app", "not written to disk");
        assert!(!server_log_file(&disabled_dir).exists());

        let _ = fs::remove_dir_all(dir);
        let _ = fs::remove_dir_all(disabled_dir);
    }

    #[test]
    fn full_log_rotates_to_previous_and_overwrites_prior_previous() {
        let dir = crate::shared::test_dir("log-rotate");
        let file = server_log_file(&dir);
        let previous = previous_log_file(&file);

        let mut log = LogFile::with_max_bytes(file.clone(), 20);
        log.write_raw("first line of text\n");
        log.write_raw("second\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), "first line of text\nsecond\n");
        assert!(!previous.exists());

        log.write_raw("third\n");
        assert_eq!(fs::read_to_string(&previous).unwrap(), "first line of text\nsecond\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), "third\n");

        // Grow the new current file past the threshold and rotate again: prior `.previous.log` is overwritten.
        log.write_raw("fourth line of text!!\n");
        log.write_raw("fifth\n");
        assert_eq!(fs::read_to_string(&previous).unwrap(), "third\nfourth line of text!!\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), "fifth\n");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn restarted_log_counts_existing_file_size_and_rotates_at_five_mib_default() {
        let dir = crate::shared::test_dir("log-restart");
        let file = server_log_file(&dir);
        let previous = previous_log_file(&file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        // Seed an existing 5 MiB file to exercise the real default LOG_FILE_MAX_BYTES threshold.
        fs::write(&file, vec![b'x'; LOG_FILE_MAX_BYTES as usize]).unwrap();

        let mut log = LogFile::open(file.clone());
        log.write_raw("after 5 mib\n");
        assert_eq!(fs::metadata(&previous).unwrap().len(), LOG_FILE_MAX_BYTES);
        assert_eq!(fs::read_to_string(&file).unwrap(), "after 5 mib\n");

        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unwritable_destination_falls_back_without_failing_caller() {
        let dir = crate::shared::test_dir("log-unwritable");
        // Put a regular file where the `logs` directory must be created.
        fs::write(dir.join("logs"), b"blocking file").unwrap();

        let mut log = LogFile::open(server_log_file(&dir));
        log.write_raw("lost\n");
        log.write_raw("lost too\n");
        assert!(log.failed);
        assert_eq!(fs::read(dir.join("logs")).unwrap(), b"blocking file");

        // Also verify when the target path itself is an existing directory.
        let as_dir = dir.join("is-a-dir");
        fs::create_dir_all(&as_dir).unwrap();
        let mut dir_log = LogFile::open(as_dir);
        dir_log.write_raw("cannot open dir as file\n");
        assert!(dir_log.failed);

        let _ = fs::remove_dir_all(dir);
    }
}
