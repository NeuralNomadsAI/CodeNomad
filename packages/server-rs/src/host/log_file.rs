//! Timestamped server log file (`log-file.ts` / `logger.ts`): appends synchronously to
//! `<config_dir>/logs/server.log` by default, rotates to `server.previous.log` at 5 MiB,
//! and abandons silently when the file cannot be opened or written.
use std::{
    cell::Cell,
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
    },
};

use chrono::{DateTime, SecondsFormat, Utc};

/// The current file and the previous one together stay below twice this size.
pub const LOG_FILE_MAX_BYTES: u64 = 5 * 1024 * 1024;

static GLOBAL: Mutex<Option<ServerLog>> = Mutex::new(None);
static ACTIVE_LEVEL: AtomicU8 = AtomicU8::new(u8::MAX);

thread_local! {
    static IN_LOG: Cell<bool> = const { Cell::new(false) };
    #[cfg(test)]
    static TEST_CAPTURE: std::cell::RefCell<Option<Vec<(Level, String, String)>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct TestCaptureGuard;

#[cfg(test)]
impl Drop for TestCaptureGuard {
    fn drop(&mut self) {
        TEST_CAPTURE.with(|cell| {
            *cell.borrow_mut() = None;
        });
    }
}

#[cfg(test)]
pub(crate) fn start_test_capture() -> TestCaptureGuard {
    TEST_CAPTURE.with(|cell| {
        *cell.borrow_mut() = Some(Vec::new());
    });
    TestCaptureGuard
}

#[cfg(test)]
pub(crate) fn take_test_capture() -> Vec<(Level, String, String)> {
    TEST_CAPTURE.with(|cell| cell.borrow_mut().as_mut().map(std::mem::take).unwrap_or_default())
}

/// Prevents self-deadlock if a panic fires while the current thread holds `GLOBAL`
/// and the global panic hook re-enters `host::log_file::error`.
struct ReentrancyGuard;

impl ReentrancyGuard {
    fn enter() -> Option<Self> {
        IN_LOG.with(|flag| if flag.replace(true) { None } else { Some(Self) })
    }
}

impl Drop for ReentrancyGuard {
    fn drop(&mut self) {
        IN_LOG.with(|flag| flag.set(false));
    }
}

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

/// Refuses an existing symlink, non-directory, or Windows reparse point (junction) before
/// creating or modifying permissions under a private directory.
fn reject_link_or_reparse_dir(path: &Path) -> io::Result<()> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(io::Error::other("Private directory must be physical"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Private directory must not be a reparse point"));
        }
    }
    Ok(())
}

/// Refuses an existing symlink or Windows reparse point at a private log file path.
fn reject_link_or_reparse_file(path: &Path) -> io::Result<()> {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return Ok(());
    };
    if meta.file_type().is_symlink() {
        return Err(io::Error::other("Server log file must not be a symlink"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Server log file must not be a reparse point"));
        }
    }
    Ok(())
}

/// Synchronous, size-rotating log file. Logging never fails its caller: a file that cannot be
/// opened or written stops being written.
pub struct LogFile {
    path: PathBuf,
    max_bytes: u64,
    /// When set (default `<config_dir>/logs/server.log`), both this config directory and its
    /// `logs` directory must pass `data_owner::protect` before any directory or file is created.
    private_config_dir: Option<PathBuf>,
    lock: Option<File>,
    failed: bool,
}

impl LogFile {
    pub fn open(path: PathBuf) -> Self {
        Self::with_protection(path, LOG_FILE_MAX_BYTES, None)
    }

    #[cfg(test)]
    pub fn with_max_bytes(path: PathBuf, max_bytes: u64) -> Self {
        Self::with_protection(path, max_bytes, None)
    }

    fn with_protection(path: PathBuf, max_bytes: u64, private_config_dir: Option<PathBuf>) -> Self {
        Self { path, max_bytes, private_config_dir, lock: None, failed: false }
    }

    fn open_lock(&self) -> io::Result<File> {
        let lock = self.path.with_added_extension("lock");
        crate::bench::checked_fixture_path(&self.path)?;
        crate::bench::checked_fixture_path(&lock)?;
        if let Some(config_dir) = &self.private_config_dir {
            reject_link_or_reparse_dir(config_dir)?;
            crate::shared::data_owner::protect(config_dir)?;
            if let Some(logs_dir) = self.path.parent()
                && !logs_dir.as_os_str().is_empty()
            {
                reject_link_or_reparse_dir(logs_dir)?;
                crate::shared::data_owner::protect(logs_dir)?;
            }
            reject_link_or_reparse_file(&lock)?;
        } else if let Some(parent) = self.path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).read(true).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(lock)
    }

    fn append(&self, line: &str) -> io::Result<()> {
        crate::bench::checked_fixture_path(&self.path)?;
        if let Some(config_dir) = &self.private_config_dir {
            reject_link_or_reparse_dir(config_dir)?;
            if let Some(dir) = self.path.parent() {
                reject_link_or_reparse_dir(dir)?;
            }
            reject_link_or_reparse_file(&self.path)?;
        }
        if fs::metadata(&self.path).is_ok_and(|meta| meta.len() >= self.max_bytes) {
            let previous = previous_log_file(&self.path);
            crate::bench::checked_fixture_path(&previous)?;
            // If another program prevents rotation, continue appending to the current file.
            let _ = fs::rename(&self.path, previous);
        }
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        options.open(&self.path)?.write_all(line.as_bytes())
    }

    /// Appends `line` synchronously, rotating before writing once `size >= max_bytes`.
    pub fn write_raw(&mut self, line: &str) {
        if self.failed {
            return;
        }
        let result = (|| -> io::Result<()> {
            // Serialize size check, rotation and append on a stable file across backends.
            // Only the lock survives a write: the log path can change under an idle writer.
            let lock = match self.lock.take() {
                Some(lock) => lock,
                None => self.open_lock()?,
            };
            lock.lock()?;
            self.append(line)?;
            lock.unlock()?;
            self.lock = Some(lock);
            Ok(())
        })();
        if result.is_err() {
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
        let file = match destination {
            Destination::Default(path) => {
                let config_dir = path.parent().and_then(Path::parent).map(Path::to_path_buf);
                Some(LogFile::with_protection(path.clone(), LOG_FILE_MAX_BYTES, config_dir))
            }
            Destination::File(path) => Some(LogFile::open(path.clone())),
            Destination::Stdout => None,
        };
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
    let Some(_reentry) = ReentrancyGuard::enter() else {
        return;
    };
    let mut logger = match &launch.log_destination {
        Destination::Default(path) => ServerLog {
            level: launch.log_level,
            file: Some(LogFile::with_protection(path.clone(), LOG_FILE_MAX_BYTES, Some(launch.settings.base.clone()))),
        },
        other => ServerLog::new(other, launch.log_level),
    };
    logger.log(Level::Info, "app", &format!("Starting CodeNomad CLI server root={}", launch.root.display()));
    if launch.auth.skip {
        logger.log(
            Level::Warn,
            "app",
            "DANGEROUS: internal authentication is disabled (--dangerously-skip-auth / CODENOMAD_SKIP_AUTH).",
        );
    }
    let active_level = if logger.file.as_ref().is_some_and(|f| !f.failed) { launch.log_level as u8 } else { u8::MAX };
    ACTIVE_LEVEL.store(active_level, Ordering::Relaxed);
    *GLOBAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(logger);
}

pub fn enabled(level: Level) -> bool {
    (level as u8) >= ACTIVE_LEVEL.load(Ordering::Relaxed)
}

pub fn log(level: Level, component: &str, message: &str) {
    let Some(_reentry) = ReentrancyGuard::enter() else {
        return;
    };
    #[cfg(test)]
    TEST_CAPTURE.with(|cell| {
        if let Some(entries) = cell.borrow_mut().as_mut() {
            entries.push((level, component.to_owned(), message.to_owned()));
        }
    });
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
        if file.failed {
            ACTIVE_LEVEL.store(u8::MAX, Ordering::Relaxed);
        }
    }
}

pub fn debug(component: &str, message: &str) {
    log(Level::Debug, component, message);
}

pub fn info(component: &str, message: &str) {
    log(Level::Info, component, message);
}

pub fn warn(component: &str, message: &str) {
    log(Level::Warn, component, message);
}

pub fn error(component: &str, message: &str) {
    log(Level::Error, component, message);
}

#[cfg(test)]
mod tests {
    use super::*;
    use regex::Regex;

    #[test]
    fn regression_boot_b6_second_writer_follows_rotation() {
        let dir = crate::shared::test_dir("boot-rotation");
        let file = server_log_file(&dir);
        let previous = previous_log_file(&file);
        let mut b = LogFile::with_max_bytes(file.clone(), 8);
        let mut a = LogFile::with_max_bytes(file.clone(), 8);
        b.write_raw("B");
        a.write_raw("1234567");
        a.write_raw("abcdefgh");
        assert_eq!(fs::read_to_string(&previous).unwrap(), "B1234567");
        a.write_raw("A");
        assert_eq!(fs::read_to_string(&previous).unwrap(), "abcdefgh");
        b.write_raw("latest");
        let failed = b.failed;
        drop((a, b));
        let current = fs::read_to_string(&file).unwrap();
        let archive = fs::read_to_string(&previous).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(current, "Alatest", "archive={archive:?}, writer B failed={failed}");
    }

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

        let log_path = server_log_file(&dir);
        let content = fs::read_to_string(&log_path).unwrap();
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

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(dir.join("logs")).unwrap().permissions().mode() & 0o777, 0o700);
            assert_eq!(fs::metadata(&log_path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        #[cfg(windows)]
        {
            assert!(crate::shared::data_owner::dacl_protected(&dir).unwrap());
            assert!(crate::shared::data_owner::dacl_protected(&dir.join("logs")).unwrap());
        }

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

    #[test]
    fn default_log_refuses_symlink_or_junction_config_and_logs_dir() {
        let dir = crate::shared::test_dir("log-reparse");
        let make_dir_link = |link: &Path, target: &Path| {
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(target, link).unwrap();
            }
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                let status = std::process::Command::new("cmd")
                    .creation_flags(0x0800_0000)
                    .args(["/C", "mklink", "/J"])
                    .arg(link)
                    .arg(target)
                    .status()
                    .unwrap();
                assert!(status.success(), "mklink /J failed");
            }
        };

        // Case 1: `<config_dir>` itself is a symlink/junction -> never create `logs/` or write crash lines into target.
        let target_cfg = dir.join("target-cfg");
        let link_cfg = dir.join("link-cfg");
        fs::create_dir_all(&target_cfg).unwrap();
        make_dir_link(&link_cfg, &target_cfg);

        let mut cfg_logger = ServerLog::new(&resolve_destination(None, &link_cfg), Level::Info);
        cfg_logger.log(Level::Info, "app", "Starting CodeNomad CLI server");
        cfg_logger.log(Level::Error, "app", "CLI server crashed err=rejected");
        assert!(!target_cfg.join("logs").exists(), "must not create logs/ inside symlink/junction config_dir");
        assert!(cfg_logger.file.as_ref().unwrap().failed);

        // Case 2: `<config_dir>` is physical, `<config_dir>/logs` is a symlink/junction -> never write into target.
        let physical_cfg = dir.join("physical-cfg");
        let target_logs = dir.join("target-logs");
        fs::create_dir_all(&physical_cfg).unwrap();
        fs::create_dir_all(&target_logs).unwrap();
        let link_logs = physical_cfg.join("logs");
        make_dir_link(&link_logs, &target_logs);

        let mut logs_logger = ServerLog::new(&resolve_destination(None, &physical_cfg), Level::Info);
        logs_logger.log(Level::Info, "app", "Starting CodeNomad CLI server");
        logs_logger.log(Level::Error, "app", "CLI server crashed err=rejected");
        assert!(!target_logs.join("server.log").exists(), "must not create server.log inside symlink/junction logs/");
        assert!(logs_logger.file.as_ref().unwrap().failed);

        // Remove links before deleting the scratch root.
        #[cfg(windows)]
        {
            let _ = fs::remove_dir(&link_cfg);
            let _ = fs::remove_dir(&link_logs);
        }
        #[cfg(unix)]
        {
            let _ = fs::remove_file(&link_cfg);
            let _ = fs::remove_file(&link_logs);
        }
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn reentrant_logging_and_panic_while_global_is_held_do_not_deadlock() {
        crate::automation::diagnostics::install();
        let dir = crate::shared::test_dir("log-reentrant");
        let file = dir.join("reentrant.log");

        struct ResetGlobal;
        impl Drop for ResetGlobal {
            fn drop(&mut self) {
                *GLOBAL.lock().unwrap_or_else(|e| e.into_inner()) = None;
            }
        }
        let _reset = ResetGlobal;
        *GLOBAL.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(ServerLog::new(&Destination::File(file.clone()), Level::Info));

        // Hold both the re-entrancy guard and `GLOBAL`, verify direct re-entrant logging returns
        // immediately, then panic so the global diagnostics panic hook re-enters `log_file::error`.
        let panicked = std::panic::catch_unwind(|| {
            let _reentry = ReentrancyGuard::enter().expect("outer re-entrancy guard");
            let _guard = GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
            error("app", "re-entrant direct");
            panic!("simulated panic while holding GLOBAL");
        });
        assert!(panicked.is_err());

        // Unwinding dropped `_reentry` and poisoned `GLOBAL`; subsequent logging must recover cleanly.
        info("app", "subsequent after panic");
        drop(_reset);

        let content = fs::read_to_string(&file).unwrap();
        assert!(content.lines().any(|line| line.ends_with("[INFO] [app] subsequent after panic")), "{content}");
        assert!(!content.contains("re-entrant direct"), "{content}");
        let _ = fs::remove_dir_all(dir);
    }
}
