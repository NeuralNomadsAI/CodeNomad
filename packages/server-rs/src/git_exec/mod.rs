//! Bounded Git command execution slots, timing instrumentation, host Git availability cache,
//! passive filter neutralization, and read-only checkout probes shared by `worktrees` and `git`.
pub(crate) mod checkout_probe;
pub(crate) mod config_guard;
pub(crate) mod config_watch;
pub(crate) mod host_git;

pub(crate) use checkout_probe::CheckoutProbe;
pub use config_guard::filter_disables;
pub(crate) use config_guard::{capture_guard_env, seed_filter_cache_from_listing};

use crate::{Error, error, shared::read_capped};
use axum::{Json, http::StatusCode as Status};
use serde_json::{Value, json};
use std::{
    future::Future,
    io,
    path::Path,
    process::Stdio,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{process::Command, sync::Semaphore};

pub fn bad(s: &str) -> Error {
    error(Status::BAD_REQUEST, s)
}

pub(crate) fn conflict(s: &str) -> Error {
    error(Status::CONFLICT, s)
}

fn coded(status: Status, msg: &str, code: &str) -> Error {
    (status, Json(json!({"error":msg,"code":code})))
}

pub(crate) fn missing_git() -> Error {
    host_git::invalidate_host_git_cache();
    coded(
        Status::SERVICE_UNAVAILABLE,
        "git_required: This Git/worktree operation requires Git in the CodeNomad backend's PATH. Conversations remain available in the explicitly opened folder. Ask your agent to help install Git, then restart CodeNomad after changing PATH.",
        "git_required",
    )
}

pub(crate) fn is_missing_git(err: &Error) -> bool {
    err.0 == Status::SERVICE_UNAVAILABLE && err.1.0.get("code").and_then(Value::as_str) == Some("git_required")
}

pub fn sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

pub(crate) static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(4));
/// Dedicated bounded slots for lightweight read-only ownership and worktree
/// verification probes (`rev-parse`, `config`, `worktree list`) so heavy UI or
/// background Git commands (`status`, `diff`, `log`) cannot starve them.
pub(crate) static PROBE_SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(4));

#[cfg(test)]
pub(crate) async fn block_git_for_test()
-> (tokio::sync::SemaphorePermit<'static>, tokio::sync::SemaphorePermit<'static>) {
    let probe = PROBE_SLOTS.acquire_many(4).await.unwrap();
    let slots = SLOTS.acquire_many(4).await.unwrap();
    (probe, slots)
}

#[derive(Default)]
pub(crate) struct GitTiming {
    slot_wait_ns: AtomicU64,
    exec_ns: AtomicU64,
    pub(crate) calls: AtomicU64,
}

impl GitTiming {
    pub(crate) fn slot_wait(&self) -> Duration {
        Duration::from_nanos(self.slot_wait_ns.load(Ordering::Relaxed))
    }

    pub(crate) fn exec(&self) -> Duration {
        Duration::from_nanos(self.exec_ns.load(Ordering::Relaxed))
    }

    pub(crate) fn calls(&self) -> u64 {
        self.calls.load(Ordering::Relaxed)
    }
}

tokio::task_local! {
    static GIT_TIMING: Arc<GitTiming>;
}

pub(crate) async fn with_timing<F: Future>(timing: Arc<GitTiming>, fut: F) -> F::Output {
    GIT_TIMING.scope(timing, fut).await
}

pub(crate) struct GitPhaseTimer {
    pub(crate) started: Instant,
    target: Option<(Arc<GitTiming>, bool)>,
}

impl GitPhaseTimer {
    pub(crate) fn new(timing: Option<&Arc<GitTiming>>, slot_wait: bool) -> Self {
        Self { started: Instant::now(), target: timing.cloned().map(|t| (t, slot_wait)) }
    }

    fn record(&mut self) -> Duration {
        let elapsed = self.started.elapsed();
        if let Some((timing, slot_wait)) = self.target.take() {
            let ns = elapsed.as_nanos().min(u64::MAX as u128) as u64;
            if slot_wait {
                timing.slot_wait_ns.fetch_add(ns, Ordering::Relaxed);
            } else {
                timing.exec_ns.fetch_add(ns, Ordering::Relaxed);
            }
        }
        elapsed
    }

    pub(crate) fn finish(mut self) -> Duration {
        self.record()
    }
}

impl Drop for GitPhaseTimer {
    fn drop(&mut self) {
        self.record();
    }
}

pub(crate) fn current_git_timing() -> Option<Arc<GitTiming>> {
    GIT_TIMING.try_with(Arc::clone).ok()
}

pub(crate) fn log_git_debug(kind: &str, args: &[&str], slot_wait: Duration, exec: Duration, result: &str) {
    if crate::host::log_file::enabled(crate::host::log_file::Level::Debug) {
        let subcmd = args.first().copied().unwrap_or("");
        crate::host::log_file::debug(
            "git",
            &format!(
                "{kind} cmd={subcmd} slot_wait_ms={} exec_ms={} result={result}",
                slot_wait.as_millis(),
                exec.as_millis(),
            ),
        );
    }
}

#[cfg(test)]
pub(crate) async fn test_git_serial() -> tokio::sync::MutexGuard<'static, ()> {
    static SERIAL: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));
    SERIAL.lock().await
}

#[derive(Clone)]
pub struct Output {
    pub code: i32,
    pub bytes: Vec<u8>,
    pub(crate) err: Vec<u8>,
}

impl Output {
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.bytes).into_owned()
    }
    pub fn ok(self) -> Result<Self, Error> {
        if self.code == 0 { Ok(self) } else { Err(bad("Git read failed")) }
    }
    pub fn not_a_repository(&self) -> bool {
        self.code == 128 && self.err.starts_with(b"fatal: not a git repository (or any ")
    }
    pub(crate) fn mutation(self) -> Result<(), Error> {
        if self.code == 0 {
            Ok(())
        } else {
            let msg = String::from_utf8_lossy(&self.err);
            Err(conflict(if msg.trim().is_empty() { "Git mutation failed" } else { msg.trim() }))
        }
    }
}

/// `core.hooksPath` names an empty folder of the server's private data
/// rather than relying on how Git for Windows maps `/dev/null`.
static HOOKS: std::sync::OnceLock<String> = std::sync::OnceLock::new();

pub fn empty_hooks(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    if std::fs::symlink_metadata(dir)?.file_type().is_symlink() || std::fs::read_dir(dir)?.next().is_some() {
        return Err(io::Error::other("Git hooks folder must be an empty physical folder"));
    }
    let dir = dir.to_str().ok_or_else(|| io::Error::other("Git hooks folder path"))?;
    let _ = HOOKS.set(format!("core.hooksPath={dir}"));
    Ok(())
}

pub(crate) fn hooks() -> &'static str {
    HOOKS.get().map_or("core.hooksPath=/dev/null", String::as_str)
}

pub fn command(dir: &Path, args: &[&str]) -> Command {
    #[cfg(test)]
    crate::worktrees::fence_test_trace::record("git command", args.first().copied().unwrap_or(""));
    let mut cmd = crate::bench::command("git");
    cmd.arg("-C")
        .arg(dir)
        .args([
            "-c",
            hooks(),
            "-c",
            "core.fsmonitor=false",
            "-c",
            "commit.gpgSign=false",
            "-c",
            "log.showSignature=false",
            "-c",
            "diff.external=",
            "-c",
            "submodule.recurse=false",
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, _) in std::env::vars_os() {
        let name = k.to_string_lossy().to_ascii_uppercase();
        if name.starts_with("GIT_")
            && !(name == "GIT_ALLOW_PROTOCOL" && crate::bench::isolated_opencode())
            && !matches!(
                name.as_str(),
                "GIT_CEILING_DIRECTORIES"
                    | "GIT_CONFIG_GLOBAL"
                    | "GIT_CONFIG_SYSTEM"
                    | "GIT_CONFIG_NOSYSTEM"
                    | "GIT_ATTR_NOSYSTEM"
                    | "GIT_AUTHOR_NAME"
                    | "GIT_AUTHOR_EMAIL"
                    | "GIT_AUTHOR_DATE"
                    | "GIT_COMMITTER_NAME"
                    | "GIT_COMMITTER_EMAIL"
                    | "GIT_COMMITTER_DATE"
            )
        {
            cmd.env_remove(k);
        }
    }
    cmd.env("GIT_TERMINAL_PROMPT", "0")
        .env("LC_ALL", "C")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_LITERAL_PATHSPECS", "1");
    #[cfg(test)]
    if std::env::var_os("CNRS_TEST_DUBIOUS_CHECKOUT_ROOT").is_some_and(|root| dir.starts_with(root)) {
        cmd.env("GIT_TEST_ASSUME_DIFFERENT_OWNER", "1");
    }
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000);
    cmd
}

pub async fn run(dir: &Path, args: &[&str], max: usize) -> Result<Output, Error> {
    run_on_slot(&SLOTS, "run", dir, args, max, || {}).await
}

pub(crate) async fn run_probe(dir: &Path, args: &[&str], max: usize) -> Result<Output, Error> {
    run_on_slot(&PROBE_SLOTS, "run_probe", dir, args, max, || {}).await
}

pub(crate) async fn run_probe_after_slot(
    dir: &Path,
    args: &[&str],
    max: usize,
    admitted: impl FnOnce(),
) -> Result<Output, Error> {
    run_on_slot(&PROBE_SLOTS, "run_probe", dir, args, max, admitted).await
}

pub(crate) async fn run_on_slot(
    slots: &Semaphore,
    kind: &str,
    dir: &Path,
    args: &[&str],
    max: usize,
    admitted: impl FnOnce(),
) -> Result<Output, Error> {
    let timing = current_git_timing();
    if let Some(t) = &timing {
        t.calls.fetch_add(1, Ordering::Relaxed);
    }
    #[cfg(test)]
    crate::worktrees::fence_test_trace::record("git semaphore", "waiting");
    let wait_timer = GitPhaseTimer::new(timing.as_ref(), true);
    let _slot = slots.acquire().await.unwrap();
    let slot_wait = wait_timer.finish();
    admitted();
    #[cfg(test)]
    let _trace = crate::worktrees::fence_test_trace::held("git semaphore");
    let exec_timer = GitPhaseTimer::new(timing.as_ref(), false);
    let mut child = match crate::bench::spawn(&mut command(dir, args)) {
        Ok(child) => child,
        Err(e) => {
            let exec = exec_timer.finish();
            log_git_debug(kind, args, slot_wait, exec, "spawn_err");
            return Err(if e.kind() == io::ErrorKind::NotFound { missing_git() } else { bad("Git could not start") });
        }
    };
    #[cfg(test)]
    checkout_probe::after_spawn().await;
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::try_join!(read_capped(out, max), read_capped(err, 32 * 1024), child.wait())
    })
    .await;
    let exec = exec_timer.finish();
    let (bytes, err, status) = match outcome {
        Ok(Ok(tuple)) => tuple,
        Ok(Err(_)) => {
            log_git_debug(kind, args, slot_wait, exec, "io_err");
            return Err(bad("Git output unavailable or too large"));
        }
        Err(_) => {
            log_git_debug(kind, args, slot_wait, exec, "timeout");
            return Err(bad("Git operation timed out"));
        }
    };
    let code = status.code().unwrap_or(-1);
    log_git_debug(kind, args, slot_wait, exec, &format!("exit_{code}"));
    Ok(Output { code, bytes, err })
}

pub async fn run_with_stdin(dir: &Path, args: &[&str], stdin_bytes: &[u8], max: usize) -> Result<Output, Error> {
    let timing = current_git_timing();
    if let Some(t) = &timing {
        t.calls.fetch_add(1, Ordering::Relaxed);
    }
    let wait_timer = GitPhaseTimer::new(timing.as_ref(), true);
    let _slot = SLOTS.acquire().await.unwrap();
    let slot_wait = wait_timer.finish();
    let exec_timer = GitPhaseTimer::new(timing.as_ref(), false);
    let mut cmd = command(dir, args);
    cmd.stdin(Stdio::piped());
    let mut child = crate::bench::spawn(&mut cmd)
        .map_err(|e| if e.kind() == io::ErrorKind::NotFound { missing_git() } else { bad("Git could not start") })?;
    let mut stdin = child.stdin.take().unwrap();
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let write_stdin = async {
        use tokio::io::AsyncWriteExt;
        match stdin.write_all(stdin_bytes).await {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {}
            Err(e) => return Err(e),
        }
        let _ = stdin.shutdown().await;
        drop(stdin);
        Ok(())
    };
    let (_, bytes, err, status) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::try_join!(write_stdin, read_capped(out, max), read_capped(err, 32 * 1024), child.wait())
    })
    .await
    .map_err(|_| bad("Git operation timed out"))?
    .map_err(|_| bad("Git output unavailable or too large"))?;
    let exec = exec_timer.finish();
    let code = status.code().unwrap_or(-1);
    log_git_debug("run_with_stdin", args, slot_wait, exec, &format!("exit_{code}"));
    Ok(Output { code, bytes, err })
}

pub struct PrefixOutput {
    pub code: i32,
    pub bytes: Vec<u8>,
    pub truncated: bool,
}

/// Runs a guarded read-only Git command and keeps up to `max` bytes of stdout.
/// When stdout exceeds `max` bytes, the child is terminated cleanly and
/// `truncated` is set to `true` rather than failing the request.
pub async fn run_prefix(dir: &Path, args: &[&str], max: usize) -> Result<PrefixOutput, Error> {
    use tokio::io::AsyncReadExt;
    let timing = current_git_timing();
    if let Some(t) = &timing {
        t.calls.fetch_add(1, Ordering::Relaxed);
    }
    #[cfg(test)]
    crate::worktrees::fence_test_trace::record("git semaphore", "waiting");
    let wait_timer = GitPhaseTimer::new(timing.as_ref(), true);
    let _slot = SLOTS.acquire().await.unwrap();
    let slot_wait = wait_timer.finish();
    #[cfg(test)]
    let _trace = crate::worktrees::fence_test_trace::held("git semaphore");
    let exec_timer = GitPhaseTimer::new(timing.as_ref(), false);
    let mut child = crate::bench::spawn(&mut command(dir, args))
        .map_err(|e| if e.kind() == io::ErrorKind::NotFound { missing_git() } else { bad("Git could not start") })?;
    let mut out = child.stdout.take().unwrap();
    let mut err = child.stderr.take().unwrap();
    let (bytes, truncated, code) = tokio::time::timeout(Duration::from_secs(15), async {
        let mut out_buf = Vec::new();
        let mut out_done = false;
        let mut err_done = false;
        let mut truncated = false;
        let mut tmp_out = [0u8; 8192];
        let mut tmp_err = [0u8; 4096];
        while !out_done {
            tokio::select! {
                r = out.read(&mut tmp_out) => {
                    let n = r?;
                    if n == 0 {
                        out_done = true;
                    } else {
                        let remaining = max.saturating_add(1).saturating_sub(out_buf.len());
                        let take = n.min(remaining);
                        out_buf.extend_from_slice(&tmp_out[..take]);
                        if out_buf.len() > max {
                            out_buf.truncate(max);
                            truncated = true;
                            out_done = true;
                        }
                    }
                }
                r = err.read(&mut tmp_err), if !err_done => {
                    if !matches!(r, Ok(n) if n > 0) {
                        err_done = true;
                    }
                }
            }
        }
        drop(out);
        if truncated {
            let _ = child.start_kill();
            drop(err);
            let status = child.wait().await?;
            Ok::<_, io::Error>((out_buf, true, status.code().unwrap_or(0)))
        } else {
            while !err_done {
                if !matches!(err.read(&mut tmp_err).await, Ok(n) if n > 0) {
                    err_done = true;
                }
            }
            let status = child.wait().await?;
            Ok((out_buf, false, status.code().unwrap_or(-1)))
        }
    })
    .await
    .map_err(|_| bad("Git operation timed out"))?
    .map_err(|_| bad("Git output unavailable or too large"))?;
    let exec = exec_timer.finish();
    log_git_debug("run_prefix", args, slot_wait, exec, &format!("exit_{code}"));
    Ok(PrefixOutput { code, bytes, truncated })
}
