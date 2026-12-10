//! Git of an owned checkout. Probes use bounded slots; explicit mutations use
//! the user's Git configuration.
mod branches;
mod checkout_probe;
pub(crate) use checkout_probe::CheckoutProbe;
mod config_guard;
pub use config_guard::filter_disables;
mod discard;
mod history;
#[cfg(test)]
mod p95_tests;
mod repository_source;
mod scoped_commit;
mod status_read;
mod user_command;
pub(crate) mod work_items;

pub fn routes() -> axum::Router<Shared> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/api/workspaces/{id}/git-branches", get(branches::list))
        .route("/api/workspaces/{id}/repository-source", get(repository_source::read))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-status", get(status_read::status))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-diff", get(status_read::diff))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-history", get(history::history))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-history/{commit}", get(history::commit_details))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-stage", post(stage))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-stage/literal", post(stage))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-unstage", post(unstage))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-unstage/literal", post(unstage))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-discard", post(discard::legacy_discard))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-discard/confirmed", post(discard::confirmed_discard))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-commit", post(commit))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-commit-amend/{head}", post(commit_amend))
        .route("/api/workspaces/{id}/git-init", post(init))
}

use crate::{Error, Shared, Workspace, error, files, shared::read_capped, worktrees};
use axum::{
    Json,
    extract::{Path as Route, State},
    http::StatusCode as Status,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    future::Future,
    io,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, LazyLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::{process::Command, sync::Semaphore};

const TWO_MIB: usize = 2 * 1024 * 1024;
fn path_text(bytes: Vec<u8>) -> Result<String, Error> {
    String::from_utf8(bytes).map_err(|_| bad("Git returned a filename that cannot be represented as UTF-8"))
}
static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(4));
/// Dedicated bounded slots for lightweight read-only ownership and worktree
/// verification probes (`rev-parse`, `config`, `worktree list`) so heavy UI or
/// background Git commands (`status`, `diff`, `log`) cannot starve them.
static PROBE_SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(4));

#[derive(Default)]
pub(crate) struct GitTiming {
    slot_wait_ns: AtomicU64,
    exec_ns: AtomicU64,
    calls: AtomicU64,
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

struct GitPhaseTimer {
    started: Instant,
    target: Option<(Arc<GitTiming>, bool)>,
}

impl GitPhaseTimer {
    fn new(timing: Option<&Arc<GitTiming>>, slot_wait: bool) -> Self {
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

    fn finish(mut self) -> Duration {
        self.record()
    }
}

impl Drop for GitPhaseTimer {
    fn drop(&mut self) {
        self.record();
    }
}

fn current_git_timing() -> Option<Arc<GitTiming>> {
    GIT_TIMING.try_with(Arc::clone).ok()
}

fn log_git_debug(kind: &str, args: &[&str], slot_wait: Duration, exec: Duration, result: &str) {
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
pub fn bad(s: &str) -> Error {
    error(Status::BAD_REQUEST, s)
}
fn conflict(s: &str) -> Error {
    error(Status::CONFLICT, s)
}
fn coded(status: Status, msg: &str, code: &str) -> Error {
    (status, Json(json!({"error":msg,"code":code})))
}
fn missing_git() -> Error {
    crate::opencode::proxy::invalidate_host_git_cache();
    coded(
        Status::SERVICE_UNAVAILABLE,
        "git_required: This Git/worktree operation requires Git in the CodeNomad backend's PATH. Conversations remain available in the explicitly opened folder. Ask your agent to help install Git, then restart CodeNomad after changing PATH.",
        "git_required",
    )
}
pub(crate) fn is_missing_git(err: &Error) -> bool {
    err.0 == Status::SERVICE_UNAVAILABLE && err.1.0.get("code").and_then(Value::as_str) == Some("git_required")
}
#[derive(Clone)]
pub struct Output {
    pub code: i32,
    pub bytes: Vec<u8>,
    err: Vec<u8>,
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
    fn mutation(self) -> Result<(), Error> {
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

async fn run_probe_after_slot(dir: &Path, args: &[&str], max: usize, admitted: impl FnOnce()) -> Result<Output, Error> {
    run_on_slot(&PROBE_SLOTS, "run_probe", dir, args, max, admitted).await
}

async fn run_on_slot(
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
pub async fn repo(app: &crate::App, id: &str, slug: &str) -> Result<Workspace, Error> {
    Ok(repo_target(app, id, slug).await?.0)
}

pub(super) async fn repo_target(
    app: &crate::App,
    id: &str,
    slug: &str,
) -> Result<(Workspace, crate::worktrees::linked::Tree, PathBuf), Error> {
    let w = app.workspace(id)?;
    let hit = crate::worktrees::linked::http_read(app, &w, crate::worktrees::linked::ReadMode::Validated).await?;
    let hit = if hit.from_cache && matches!(hit.snapshot, crate::worktrees::linked::HttpSnapshot::NonGit) {
        let dot_git = w.path.join(".git");
        let appeared =
            tokio::task::spawn_blocking(move || std::fs::symlink_metadata(&dot_git).is_ok()).await.unwrap_or(false);
        if appeared {
            crate::worktrees::linked::http_read(app, &w, crate::worktrees::linked::ReadMode::Fresh).await?
        } else {
            hit
        }
    } else {
        hit
    };
    let mut cat = match hit.snapshot {
        crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(missing_git()),
        crate::worktrees::linked::HttpSnapshot::NonGit => return Err(bad("Workspace is not a Git repository")),
        crate::worktrees::linked::HttpSnapshot::Git(cat) => cat,
    };
    if hit.from_cache {
        let (root_live, tree_ok) = {
            let cat_clone = std::sync::Arc::clone(&cat);
            let opened = w.path.clone();
            let slug_owned = slug.to_owned();
            tokio::task::spawn_blocking(move || {
                let root_live = cat_clone.root_live_for(&opened);
                let tree_ok = root_live
                    && cat_clone.get(&slug_owned).ok().is_some_and(|t| t.direct_folder() && t.contains_live(&t.path));
                (root_live, tree_ok)
            })
            .await
            .unwrap_or((false, false))
        };
        if !tree_ok {
            let missing_slug = root_live && cat.get(slug).is_err();
            if !missing_slug || !hit.refreshed_on_miss {
                let retry_mode = if missing_slug {
                    crate::worktrees::linked::ReadMode::RefreshOnMiss(hit.generation)
                } else {
                    crate::worktrees::linked::ReadMode::Fresh
                };
                let fresh = crate::worktrees::linked::http_read(app, &w, retry_mode).await?;
                cat = match fresh.snapshot {
                    crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(missing_git()),
                    crate::worktrees::linked::HttpSnapshot::NonGit => {
                        return Err(bad("Workspace is not a Git repository"));
                    }
                    crate::worktrees::linked::HttpSnapshot::Git(cat) => cat,
                };
                if fresh.from_cache {
                    let cat_clone = std::sync::Arc::clone(&cat);
                    let slug_owned = slug.to_owned();
                    let still_live = tokio::task::spawn_blocking(move || {
                        cat_clone.get(&slug_owned).ok().is_none_or(|t| t.direct_folder() && t.contains_live(&t.path))
                    })
                    .await
                    .unwrap_or(false);
                    if !still_live {
                        let forced =
                            crate::worktrees::linked::http_read(app, &w, crate::worktrees::linked::ReadMode::Fresh)
                                .await?;
                        cat = match forced.snapshot {
                            crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(missing_git()),
                            crate::worktrees::linked::HttpSnapshot::NonGit => {
                                return Err(bad("Workspace is not a Git repository"));
                            }
                            crate::worktrees::linked::HttpSnapshot::Git(cat) => cat,
                        };
                    }
                }
            }
        }
    }
    let tree = cat.get(slug)?;
    if !tree.direct_folder() {
        return Err(error(Status::NOT_FOUND, "Worktree folder is missing"));
    }
    let opened = w.path.clone();
    Ok((crate::worktrees::linked::scope(w, tree), tree.clone(), opened))
}
pub fn sha(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}
fn notify(app: &crate::App, opened: &Path, directory: &Path, registered: &Path) {
    worktrees::emit_git_changed(app, opened, directory, registered);
}
#[derive(Deserialize)]
pub struct Paths {
    paths: Vec<String>,
}
pub async fn stage(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Json(body): Json<Paths>,
) -> Result<Json<Value>, Error> {
    paths(app, id, slug, body.paths, true).await
}
pub async fn unstage(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Json(body): Json<Paths>,
) -> Result<Json<Value>, Error> {
    paths(app, id, slug, body.paths, false).await
}
async fn apply_paths_with(
    dir: &Path,
    stage: bool,
    validated: &[String],
    verify_live: impl Fn() -> Result<(), Error>,
    configure: impl Fn(&mut Command),
) -> Result<(), Error> {
    let args: &[&str] = if stage {
        &["add", "--pathspec-from-file=-", "--pathspec-file-nul"]
    } else {
        let mut head_cmd = user_command::literal_command(dir, &["rev-parse", "--verify", "HEAD"]);
        configure(&mut head_cmd);
        if user_command::execute(head_cmd).await?.code == 0 {
            &["restore", "--staged", "--pathspec-from-file=-", "--pathspec-file-nul"]
        } else {
            &["rm", "--cached", "--quiet", "--pathspec-from-file=-", "--pathspec-file-nul"]
        }
    };
    verify_live()?;
    let mut stdin_bytes = Vec::with_capacity(validated.iter().map(|p| p.len() + 1).sum());
    for path in validated {
        stdin_bytes.extend_from_slice(path.as_bytes());
        stdin_bytes.push(0);
    }
    let mut cmd = user_command::literal_command(dir, args);
    configure(&mut cmd);
    user_command::execute_with_stdin(cmd, stdin_bytes).await?.mutation()
}

fn collect_gitlinks(
    text: &str,
    allowed: &std::collections::HashSet<&str>,
    out: &mut std::collections::HashSet<String>,
) {
    for record in text.split_terminator('\0') {
        let Some((meta, path)) = record.split_once('\t') else { continue };
        if meta.split_whitespace().next() == Some("160000") && allowed.contains(path) {
            out.insert(path.to_owned());
        }
    }
}

/// Returns the subset of `candidates` tracked as Git submodules (mode `160000`).
/// Staging only checks the index (`ls-files --stage`) so a directory removed from
/// the index and turned into ordinary files cannot be staged recursively even if
/// `HEAD` still holds a `160000` entry at that path. Unstaging (`include_head = true`)
/// also checks `HEAD` (`ls-tree -d HEAD`) so `git restore --staged` can restore a
/// removed submodule entry. Exact path matching keeps parent folders refused.
async fn gitlink_paths(
    dir: &Path,
    candidates: &[String],
    include_head: bool,
) -> Result<std::collections::HashSet<String>, Error> {
    let mut found = std::collections::HashSet::new();
    for chunk in candidates.chunks(64) {
        let allowed: std::collections::HashSet<&str> = chunk.iter().map(String::as_str).collect();
        let mut index_args = Vec::with_capacity(chunk.len() + 4);
        index_args.extend(["ls-files", "--stage", "-z", "--"]);
        index_args.extend(chunk.iter().map(String::as_str));
        let index_out = run_prefix(dir, &index_args, TWO_MIB).await?;
        if !index_out.truncated && index_out.code != 0 {
            return Err(bad("Git read failed"));
        }
        let mut index_bytes = index_out.bytes;
        if index_out.truncated {
            match index_bytes.iter().rposition(|&b| b == 0) {
                Some(pos) => index_bytes.truncate(pos + 1),
                None => index_bytes.clear(),
            }
        }
        collect_gitlinks(&String::from_utf8_lossy(&index_bytes), &allowed, &mut found);

        if !include_head {
            continue;
        }
        let missing: Vec<&str> = chunk.iter().map(String::as_str).filter(|p| !found.contains(*p)).collect();
        if missing.is_empty() {
            continue;
        }
        let missing_set: std::collections::HashSet<&str> = missing.iter().copied().collect();
        let mut head_args = Vec::with_capacity(missing.len() + 5);
        head_args.extend(["ls-tree", "-d", "-z", "HEAD", "--"]);
        head_args.extend(missing);
        let head_out = run(dir, &head_args, TWO_MIB).await?;
        if head_out.code == 0 {
            collect_gitlinks(&head_out.text(), &missing_set, &mut found);
        }
    }
    Ok(found)
}

async fn paths(app: Shared, id: String, slug: String, items: Vec<String>, stage: bool) -> Result<Json<Value>, Error> {
    if items.is_empty() {
        return Err(bad("Invalid path count"));
    }
    let (w, tree, opened) = repo_target(&app, &id, &slug).await?;
    let admitted = crate::worktrees::fence::admit(&[crate::worktrees::fence::identity(tree.registered())])?;
    app.workspace(&id)?;
    let w_check = w.clone();
    let (validated, dir_candidates) = tokio::task::spawn_blocking(move || -> Result<_, Error> {
        files::root(&w_check)?;
        let mut seen = std::collections::HashSet::with_capacity(items.len());
        let mut validated = Vec::with_capacity(items.len());
        let mut dir_candidates = Vec::new();
        for p in items {
            let p = files::git_relative(&p)?;
            crate::files::links::guard(&w_check.path, &p)?;
            if seen.insert(p.clone()) {
                // A link is staged as a link (Git's own rule); folders are refused unless tracked as a gitlink (160000).
                if std::fs::symlink_metadata(crate::files::links::target(&w_check.path, &p)).is_ok_and(|m| m.is_dir()) {
                    dir_candidates.push(p.clone());
                }
                validated.push(p);
            }
        }
        Ok((validated, dir_candidates))
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))??;
    if !dir_candidates.is_empty() {
        let gitlinks = gitlink_paths(&w.path, &dir_candidates, !stage).await?;
        if dir_candidates.iter().any(|p| !gitlinks.contains(p)) {
            return Err(bad("Staging requires individual files"));
        }
    }
    tokio::spawn(async move {
        let _admitted = admitted;
        let root = user_command::run(&w.path, &["rev-parse", "--show-toplevel"]).await?;
        if root.code != 0
            || dunce::canonicalize(root.text().trim_end_matches(['\r', '\n'])).as_deref().ok()
                != Some(tree.registered())
            || !tree.contains_live(&w.path)
            || app.workspace(&id).is_err()
        {
            return Err(conflict("Worktree changed"));
        }
        apply_paths_with(
            &w.path,
            stage,
            &validated,
            || {
                if !tree.contains_live(&w.path) || app.workspace(&id).is_err() {
                    return Err(conflict("Worktree changed"));
                }
                Ok(())
            },
            |_| {},
        )
        .await?;
        notify(&app, &opened, &w.path, tree.registered());
        Ok(Json(json!({"ok":true})))
    })
    .await
    .map_err(|_| conflict("Git outcome unavailable"))?
}
async fn head_exists(path: &Path) -> Result<bool, Error> {
    let out = user_command::run(path, &["rev-parse", "--verify", "--quiet", "HEAD"]).await?;
    if out.code == 0 {
        Ok(true)
    } else if out.code == 1 && out.err.is_empty() {
        Ok(false)
    } else {
        Err(bad("Git read failed"))
    }
}
#[derive(Deserialize)]
pub struct Commit {
    message: String,
}
#[derive(Deserialize)]
pub struct Amend {
    message: String,
    reference: String,
}
pub async fn commit(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Json(body): Json<Commit>,
) -> Result<Json<Value>, Error> {
    commit_inner(app, id, slug, body.message, None).await
}
pub async fn commit_amend(
    State(app): State<Shared>,
    Route((id, slug, head)): Route<(String, String, String)>,
    Json(body): Json<Amend>,
) -> Result<Json<Value>, Error> {
    if !sha(&head) {
        return Err(bad("Invalid commit ID"));
    }
    commit_inner(app, id, slug, body.message, Some((head, body.reference))).await
}
async fn commit_inner(
    app: Shared,
    id: String,
    slug: String,
    raw_message: String,
    amend_head: Option<(String, String)>,
) -> Result<Json<Value>, Error> {
    let message = raw_message.trim();
    if message.is_empty() || message.len() > 16384 || message.contains('\0') {
        return Err(bad("Invalid commit message"));
    }
    let (w, tree, opened) = repo_target(&app, &id, &slug).await?;
    let admitted = crate::worktrees::fence::admit(&[crate::worktrees::fence::identity(tree.registered())])?;
    app.workspace(&id)?;
    if !tree.contains_live(&w.path) {
        return Err(error(Status::CONFLICT, "Worktree changed"));
    }
    let message = message.to_owned();
    tokio::spawn(async move {
        let _admitted = admitted;
        let root = user_command::run(&w.path, &["rev-parse", "--show-toplevel"]).await?.ok()?;
        if dunce::canonicalize(root.text().trim()).as_deref().ok() != Some(tree.registered())
            || !tree.contains_live(&w.path)
            || app.workspace(&id).is_err()
        {
            return Err(conflict("Worktree changed"));
        }
        let prefix = if w.path != tree.registered() {
            let prefix = w.path.strip_prefix(tree.registered()).map_err(|_| conflict("Worktree changed"))?;
            Some(prefix)
        } else {
            None
        };
        let expected = amend_head.as_ref().map(|(head, reference)| (head.as_str(), reference.as_str()));
        let published = if prefix.is_some() || expected.is_some() {
            Some(scoped_commit::commit(&w.path, prefix, &app.data, &message, expected).await?)
        } else {
            user_command::run(&w.path, &["commit", "-m", &message]).await?.mutation()?;
            None
        };
        notify(&app, &opened, &w.path, tree.registered());
        let mut ack = json!({"ok":true});
        if let Some(head) = published {
            ack["commitSha"] = json!(head);
        } else if let Ok(head) = user_command::run(&w.path, &["rev-parse", "HEAD"]).await
            && head.code == 0
            && sha(head.text().trim())
        {
            ack["commitSha"] = json!(head.text().trim());
        }
        Ok(Json(ack))
    })
    .await
    .map_err(|_| conflict("Git outcome unavailable"))?
}
#[derive(Deserialize)]
pub struct Init {
    directory: String,
}
struct GitInitReservation(String);

impl Drop for GitInitReservation {
    fn drop(&mut self) {
        let mut active = GIT_INIT_ACTIVE.lock().unwrap();
        if let Some(pos) = active.iter().position(|entry| entry == &self.0) {
            active.remove(pos);
        }
    }
}

static GIT_INIT_ACTIVE: LazyLock<std::sync::Mutex<Vec<String>>> = LazyLock::new(Default::default);

fn git_init_paths_overlap(left: &str, right: &str) -> bool {
    let contains = |root: &str, target: &str| {
        target == root
            || (target.starts_with(root) && (root.ends_with('/') || target.as_bytes().get(root.len()) == Some(&b'/')))
    };
    contains(left, right) || contains(right, left)
}

fn reserve_git_init(path: &Path) -> Result<GitInitReservation, Error> {
    let key = crate::worktrees::fence::normalize(&crate::worktrees::fence::identity(path));
    let mut active = GIT_INIT_ACTIVE.lock().unwrap();
    if active.iter().any(|existing| git_init_paths_overlap(existing, &key)) {
        return Err(coded(Status::CONFLICT, "Git initialization is already in progress", "git_init_in_progress"));
    }
    active.push(key.clone());
    Ok(GitInitReservation(key))
}

pub async fn init(
    State(app): State<Shared>,
    Route(id): Route<String>,
    axum::Extension(principal): axum::Extension<crate::auth::Principal>,
    Json(body): Json<Init>,
) -> Result<Json<Value>, Error> {
    principal.live()?;
    let w = app.workspace(&id)?;
    let mismatch =
        || coded(Status::CONFLICT, "Only the opened folder can be initialized", "git_init_directory_mismatch");
    let exists = || coded(Status::CONFLICT, "Folder already belongs to a Git repository", "git_init_repository_exists");
    let fail = || coded(Status::BAD_GATEWAY, "Git initialization failed", "git_init_failed");
    let requested = body.directory;
    let w_for_check = w.clone();
    let identity = tokio::task::spawn_blocking(move || {
        files::directory(&w_for_check, Some(&requested)).map_err(|_| ())?;
        files::host_identity(&w_for_check.path).map_err(|_| ())
    })
    .await
    .map_err(|_| mismatch())?
    .map_err(|_| mismatch())?;
    let _admitted = crate::worktrees::fence::admit(&[crate::worktrees::fence::identity(&w.path)])?;
    let _init_guard = reserve_git_init(&w.path)?;
    match worktrees::root_only(&w).await? {
        None => return Err(exists()),
        Some(false) => return Err(missing_git()),
        Some(true) => {}
    }
    let native = w.location["directory"].as_str().ok_or_else(mismatch)?.to_owned();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let endpoint = app.native.acquire(deadline).await.map_err(|_| fail())?;
    let current = app
        .native
        .request_at(&endpoint, reqwest::Method::GET, "/api/location")
        .query(&[("location[directory]", native.as_str())])
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|_| fail())?
        .error_for_status()
        .map_err(|_| fail())?
        .json::<Value>()
        .await
        .map_err(|_| fail())?;
    let target = current["project"]["directory"].as_str().ok_or_else(mismatch)?.to_owned();
    match worktrees::root_only(&w).await? {
        None => return Err(exists()),
        Some(false) => return Err(missing_git()),
        Some(true) => {}
    }
    let w_for_recheck = w.clone();
    let expected_identity = identity.clone();
    tokio::task::spawn_blocking(move || {
        files::directory(&w_for_recheck, Some(&target)).map_err(|_| ())?;
        if files::host_identity(&w_for_recheck.path).ok().as_ref() != Some(&expected_identity) {
            return Err(());
        }
        Ok(())
    })
    .await
    .map_err(|_| mismatch())?
    .map_err(|_| mismatch())?;
    if !crate::sessions::permission_mode::workspace_current(&app, &w) {
        return Err(crate::not_found());
    }
    if !app.native.current(&endpoint) {
        return Err(fail());
    }
    principal.live()?;
    // Run the mutating native `vcs.init` and post-init cache invalidation/notifications inside a
    // detached task so a client disconnect mid-init cannot leave stale `NonGit` cache entries.
    tokio::spawn(async move {
        let _admitted = _admitted;
        let _init_guard = _init_guard;
        if !crate::sessions::permission_mode::workspace_current(&app, &w) {
            return Err(crate::not_found());
        }
        if !app.native.current(&endpoint) {
            return Err(fail());
        }
        principal.live()?;
        let invalidate = worktrees::linked::blocking_invalidation(&app);
        let response = app
            .native
            .request_at(&endpoint, reqwest::Method::POST, "/api/vcs/init")
            .query(&[("location[directory]", native.as_str()), ("provider", "git")])
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|_| fail())?;
        match response.status().as_u16() {
            200..=299 => {
                worktrees::linked::invalidate_blocking(&app);
                invalidate.disarm();
                worktrees::linked::emit_git_init_changed(&app, &w.path).await;
                Ok(Json(json!({"ok":true})))
            }
            409 => Err(exists()),
            501 => Err(coded(Status::NOT_IMPLEMENTED, "Git initialization is unsupported", "git_init_unsupported")),
            _ => Err(fail()),
        }
    })
    .await
    .map_err(|_| fail())?
}

/// Both sides of one file diff: base64 images, else text unless either side holds a NUL.
fn sides(out: &mut Value, image: Option<&str>, before: Option<Vec<u8>>, after: Option<Vec<u8>>) {
    use base64::{Engine, engine::general_purpose::STANDARD};
    if let Some(mime) = image {
        out["isBinary"] = json!(true);
        out["image"] = json!({"mime": mime, "before": before.map(|b| STANDARD.encode(b)), "after": after.map(|b| STANDARD.encode(b))});
        return;
    }
    let (before, after) = (before.unwrap_or_default(), after.unwrap_or_default());
    if before.contains(&0) || after.contains(&0) {
        out["isBinary"] = json!(true);
    } else {
        out["before"] = json!(String::from_utf8_lossy(&before));
        out["after"] = json!(String::from_utf8_lossy(&after));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{App, auth, opencode, settings};
    use axum::{Router, extract::Request, http::Method, response::IntoResponse, routing::any};
    use std::{path::PathBuf, process::Command as StdCommand, sync::Arc};
    use uuid::Uuid;

    struct FixtureGuard {
        dir: PathBuf,
        http: tokio::task::JoinHandle<()>,
    }

    impl Drop for FixtureGuard {
        fn drop(&mut self) {
            self.http.abort();
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    async fn fake_native(State(root): State<PathBuf>, request: Request) -> impl IntoResponse {
        match (request.method().clone(), request.uri().path()) {
            (Method::GET, "/api/location") => {
                let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                    .ok()
                    .and_then(|url| {
                        url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                    })
                    .unwrap_or_else(|| root.to_string_lossy().into_owned());
                Json(json!({
                    "directory": requested,
                    "project": { "id": "project_fixture", "directory": root, "canonical": root },
                }))
                .into_response()
            }
            (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
            (Method::GET, "/api/worktree") => Json(json!([{"directory": root}])).into_response(),
            _ => Status::NOT_IMPLEMENTED.into_response(),
        }
    }

    async fn response_json(resp: axum::response::Response) -> (axum::http::HeaderMap, Value) {
        assert_eq!(resp.status(), Status::OK);
        let headers = resp.headers().clone();
        let bytes = axum::body::to_bytes(resp.into_body(), 2 * 1024 * 1024).await.unwrap();
        (headers, serde_json::from_slice(&bytes).unwrap())
    }

    fn raw_git(dir: &Path, args: &[&str]) -> Vec<u8> {
        let mut cmd = StdCommand::new("git");
        cmd.arg("-C").arg(dir).args(args);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
                cmd.env_remove(key);
            }
        }
        let out = cmd
            .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    }

    #[tokio::test]
    async fn local_lfs_filter_allows_stage_unstage_and_commit_while_reads_stay_guarded() {
        let dir = crate::shared::test_dir("git-local-lfs-config");
        let repo_dir = dir.join("repo");
        let empty_hooks = dir.join("empty-hooks");
        std::fs::create_dir_all(&repo_dir).unwrap();
        std::fs::create_dir_all(&empty_hooks).unwrap();
        raw_git(&repo_dir, &["init", "-q"]);
        raw_git(&repo_dir, &["config", "user.name", "tester"]);
        raw_git(&repo_dir, &["config", "user.email", "tester@example.com"]);
        raw_git(&repo_dir, &["config", "commit.gpgSign", "false"]);
        raw_git(&repo_dir, &["config", "core.hooksPath", empty_hooks.to_str().unwrap()]);
        let pointer = "version https://git-lfs.github.com/spec/v1\noid sha256:1111\nsize 18\n";
        raw_git(
            &repo_dir,
            &[
                "config",
                "filter.testlfs.clean",
                "printf 'version https://git-lfs.github.com/spec/v1\\noid sha256:1111\\nsize 18\\n'",
            ],
        );
        raw_git(&repo_dir, &["config", "filter.testlfs.required", "true"]);
        std::fs::write(repo_dir.join(".gitattributes"), "*.bin filter=testlfs -text\n").unwrap();
        std::fs::write(repo_dir.join("asset.bin"), b"\x00\x01LOCAL-LFS-PAYLOAD\xff").unwrap();

        let root = dunce::canonicalize(&repo_dir).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native = opencode::Native::test_connection(listener.local_addr().unwrap());
        let stub_root = root.clone();
        let http = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(stub_root)).await.unwrap()
        });
        let _guard = FixtureGuard { dir: dir.clone(), http };

        let auth = auth::Auth::new(auth::Settings {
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
        let settings =
            settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            root.clone(),
            false,
            settings,
            Value::Null,
            native,
            PathBuf::new(),
            None,
            files::watch::Watches::new(tx),
        ));
        let id = Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "running",
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        });
        let id_str = id.to_string();

        // Passive status read succeeds on a repo with local LFS filter without executing the filter.
        let marker = dir.join("passive-filter-ran");
        raw_git(
            &repo_dir,
            &[
                "config",
                "filter.testlfs.smudge",
                &format!("sh -c 'touch \"{}\" && cat'", marker.to_string_lossy().replace('\\', "/")),
            ],
        );
        let (_, status_rows) = response_json(
            status_read::status(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
            )
            .await
            .unwrap(),
        )
        .await;
        assert!(
            status_rows.as_array().unwrap().iter().any(|r| r["path"] == "asset.bin"),
            "status must include asset.bin: {status_rows}"
        );
        assert!(!marker.exists(), "passive status read must neutralize local filter drivers");

        // Explicit stage honors the local LFS filter and indexes the pointer, not raw binary bytes.
        assert_eq!(
            stage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: vec!["asset.bin".into()] }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        assert_eq!(raw_git(&repo_dir, &["cat-file", "-p", ":asset.bin"]), pointer.as_bytes());

        // Explicit unstage succeeds on the same locally configured repository.
        assert_eq!(
            unstage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: vec!["asset.bin".into()] }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        assert!(raw_git(&repo_dir, &["ls-files", "--cached"]).is_empty());

        // Re-stage and commit through the explicit mutation routes.
        assert_eq!(
            stage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: vec!["asset.bin".into()] }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        let committed = commit(
            State(app.clone()),
            Route((id_str, "root".into())),
            Json(Commit { message: "add lfs asset".into() }),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(committed["ok"], true);
        assert!(committed["commitSha"].as_str().is_some_and(sha), "{committed}");
        assert_eq!(raw_git(&repo_dir, &["show", "HEAD:asset.bin"]), pointer.as_bytes());
    }

    #[test]
    fn read_command_preserves_global_and_system_git_config() {
        let dir = crate::shared::test_dir("git-read-preserves-config");
        let cmd = command(&dir, &["rev-parse", "--show-toplevel"]);
        let envs: Vec<(String, Option<String>)> = cmd
            .as_std()
            .get_envs()
            .map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|s| s.to_string_lossy().into_owned())))
            .collect();
        for forbidden_override in ["GIT_CONFIG_GLOBAL", "GIT_CONFIG_SYSTEM", "GIT_CONFIG_NOSYSTEM", "GIT_ATTR_NOSYSTEM"]
        {
            assert!(
                !envs.iter().any(|(k, _)| k.eq_ignore_ascii_case(forbidden_override)),
                "git::command must not override or strip {forbidden_override}: {envs:?}"
            );
        }
        assert!(
            envs.iter().any(|(k, v)| k == "GIT_TERMINAL_PROMPT" && v.as_deref() == Some("0")),
            "git::command must keep GIT_TERMINAL_PROMPT=0"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reserve_git_init_blocks_overlapping_ancestor_and_descendant_paths() {
        let dir = crate::shared::test_dir("git-init-overlap");
        let parent = dir.join("parent");
        let child = parent.join("child");
        let sibling = dir.join("sibling");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::create_dir_all(&sibling).unwrap();

        let guard = reserve_git_init(&parent).expect("first reservation succeeds");
        assert!(reserve_git_init(&parent).is_err(), "duplicate reservation must fail");
        assert!(reserve_git_init(&child).is_err(), "descendant reservation must fail while parent initializes");
        let sibling_guard = reserve_git_init(&sibling).expect("disjoint sibling must be allowed");
        drop(guard);
        let child_guard = reserve_git_init(&child).expect("child allowed after parent finishes");
        assert!(reserve_git_init(&parent).is_err(), "ancestor reservation must fail while child initializes");
        drop(child_guard);
        drop(sibling_guard);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn git_init_notifies_sibling_and_nested_workspaces_but_skips_nested_git_repos() {
        let _serial = test_git_serial().await;
        let dir = crate::shared::test_dir("git-init-notify");
        let root = dir.join("project");
        let nested = root.join("sub");
        let nested_repo = root.join("nested-repo");
        let nested_repo_pkg = nested_repo.join("pkg");
        let outside = dir.join("other");
        std::fs::create_dir_all(&nested).unwrap();
        std::fs::create_dir_all(&nested_repo_pkg).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        raw_git(&nested_repo, &["init", "-q"]);
        let (app, _id, _guard) = build_git_fixture("git-init-notify", &root).await;
        let root_canon = dunce::canonicalize(&root).unwrap();
        let nested_canon = dunce::canonicalize(&nested).unwrap();
        let nested_repo_canon = dunce::canonicalize(&nested_repo).unwrap();
        let nested_repo_pkg_canon = dunce::canonicalize(&nested_repo_pkg).unwrap();
        let outside_canon = dunce::canonicalize(&outside).unwrap();
        let sibling_id = Uuid::new_v4();
        let nested_id = Uuid::new_v4();
        let nested_repo_id = Uuid::new_v4();
        let nested_repo_pkg_id = Uuid::new_v4();
        let outside_id = Uuid::new_v4();
        {
            let mut store = app.inner.lock().unwrap();
            let base = store.workspaces[0].clone();
            let mut sib = base.clone();
            sib.id = sibling_id;
            let mut sub = base.clone();
            sub.id = nested_id;
            sub.path = nested_canon.clone();
            sub.location = json!({"directory": nested_canon});
            let mut nr = base.clone();
            nr.id = nested_repo_id;
            nr.path = nested_repo_canon.clone();
            nr.location = json!({"directory": nested_repo_canon});
            let mut nr_pkg = base.clone();
            nr_pkg.id = nested_repo_pkg_id;
            nr_pkg.path = nested_repo_pkg_canon.clone();
            nr_pkg.location = json!({"directory": nested_repo_pkg_canon});
            let mut ext = base;
            ext.id = outside_id;
            ext.path = outside_canon.clone();
            ext.location = json!({"directory": outside_canon});
            store.workspaces.push(sib);
            store.workspaces.push(sub);
            store.workspaces.push(nr);
            store.workspaces.push(nr_pkg);
            store.workspaces.push(ext);
        }
        let stream = app.events.subscribe();
        worktrees::linked::emit_git_init_changed(&app, &root_canon).await;
        let mut worktree_events = std::collections::HashSet::new();
        let mut file_events = std::collections::HashSet::new();
        while let crate::events::Next::Frame(frame) = app.events.pop(&stream) {
            let event: Value = serde_json::from_str(&frame).unwrap();
            if let Some(wid) = event["workspaceId"].as_str() {
                if event["type"] == "workspace.worktreesChanged" {
                    worktree_events.insert(wid.to_owned());
                } else if event["type"] == "workspace.filesChanged" {
                    file_events.insert(wid.to_owned());
                }
            }
        }
        assert!(worktree_events.contains(&sibling_id.to_string()));
        assert!(worktree_events.contains(&nested_id.to_string()));
        assert!(
            !worktree_events.contains(&nested_repo_id.to_string()),
            "nested independent Git repo must not be notified"
        );
        assert!(
            !worktree_events.contains(&nested_repo_pkg_id.to_string()),
            "subfolder inside nested independent Git repo must not be notified"
        );
        assert!(!worktree_events.contains(&outside_id.to_string()));
        assert!(file_events.contains(&sibling_id.to_string()));
        assert!(file_events.contains(&nested_id.to_string()));
        assert!(!file_events.contains(&nested_repo_id.to_string()));
        assert!(!file_events.contains(&nested_repo_pkg_id.to_string()));
        assert!(!file_events.contains(&outside_id.to_string()));
    }

    #[tokio::test]
    async fn git_init_refuses_retired_endpoint_and_cancellation_releases_reservation_and_invalidates_once() {
        use std::sync::atomic::AtomicUsize;
        use tokio::sync::Notify;
        use tokio_util::sync::CancellationToken;

        let _serial = test_git_serial().await;

        struct MockInitState {
            root: PathBuf,
            app: std::sync::Mutex<Option<Shared>>,
            retire_on_location: std::sync::atomic::AtomicBool,
            vcs_init_calls: AtomicUsize,
            vcs_init_entered: Notify,
            vcs_init_release: Notify,
        }

        async fn mock_init_native(State(state): State<Arc<MockInitState>>, request: Request) -> impl IntoResponse {
            match (request.method().clone(), request.uri().path()) {
                (Method::GET, "/api/location") => {
                    if state.retire_on_location.load(Ordering::SeqCst) {
                        if let Some(app) = state.app.lock().unwrap().as_ref()
                            && let Some(ep) = app.native.endpoint()
                        {
                            app.native.invalidate_test_endpoint(&ep);
                        }
                    }
                    Json(json!({
                        "directory": state.root,
                        "project": { "id": "global", "directory": state.root, "canonical": state.root },
                    }))
                    .into_response()
                }
                (Method::POST, "/api/vcs/init") => {
                    state.vcs_init_calls.fetch_add(1, Ordering::SeqCst);
                    state.vcs_init_entered.notify_waiters();
                    state.vcs_init_release.notified().await;
                    Json(json!({"ok": true})).into_response()
                }
                _ => Status::NOT_IMPLEMENTED.into_response(),
            }
        }

        let make_env = |label: &'static str, retire_on_location: bool| async move {
            let dir = crate::shared::test_dir(label);
            let folder = dir.join("plain");
            std::fs::create_dir_all(&folder).unwrap();
            let root = dunce::canonicalize(&folder).unwrap();
            let state = Arc::new(MockInitState {
                root: root.clone(),
                app: std::sync::Mutex::new(None),
                retire_on_location: std::sync::atomic::AtomicBool::new(retire_on_location),
                vcs_init_calls: AtomicUsize::new(0),
                vcs_init_entered: Notify::new(),
                vcs_init_release: Notify::new(),
            });
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let native = opencode::Native::test_connection(listener.local_addr().unwrap());
            let http = tokio::spawn({
                let state = Arc::clone(&state);
                async move {
                    axum::serve(listener, Router::new().fallback(any(mock_init_native)).with_state(state))
                        .await
                        .unwrap()
                }
            });
            let auth = auth::Auth::new(auth::Settings {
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
            let settings = settings::Settings::new(settings::document::Location::resolve(
                dir.join("config.yaml").to_str().unwrap(),
            ));
            let app = Arc::new(App::new(
                auth,
                0,
                dir.clone(),
                dir.clone(),
                false,
                settings,
                Value::Null,
                native,
                PathBuf::new(),
                None,
                files::watch::Watches::new(tx),
            ));
            let id = Uuid::new_v4();
            app.inner.lock().unwrap().workspaces.push(Workspace {
                id,
                request_id: None,
                path: root.clone(),
                name: None,
                status: "running",
                proxy_path: format!("/workspaces/{id}/instance"),
                binary_id: PathBuf::new(),
                binary_label: String::new(),
                created_at: String::new(),
                updated_at: String::new(),
                location: json!({"directory": root}),
                temporary: None,
            });
            *state.app.lock().unwrap() = Some(app.clone());
            (app, id.to_string(), root, state, FixtureGuard { dir, http })
        };

        // 1. Endpoint retired mid-flight during /api/location must fail with 502 git_init_failed
        //    and must never dispatch POST /api/vcs/init.
        {
            let (app, id, root, state, _guard) = make_env("git-init-retired", true).await;
            let principal = crate::auth::Principal(CancellationToken::new());
            let err = init(
                State(app.clone()),
                Route(id),
                axum::Extension(principal),
                Json(Init { directory: root.to_string_lossy().into_owned() }),
            )
            .await
            .unwrap_err();
            assert_eq!(err.0, Status::BAD_GATEWAY);
            assert_eq!(err.1.0["code"], "git_init_failed");
            assert_eq!(state.vcs_init_calls.load(Ordering::SeqCst), 0);
            // Reservation must also be released on failure.
            drop(reserve_git_init(&root).expect("reservation released after retired endpoint refusal"));
        }

        // 2. Dropping/cancelling the client future while POST /api/vcs/init is in flight must let
        //    the detached task finish, release the reservation, and invalidate the cache exactly once.
        {
            let (app, id, root, state, _guard) = make_env("git-init-cancel", false).await;
            let rev_before = worktrees::inventory_revision(&app);
            let stream = app.events.subscribe();
            let principal = crate::auth::Principal(CancellationToken::new());
            let mut req = Box::pin(init(
                State(app.clone()),
                Route(id.clone()),
                axum::Extension(principal),
                Json(Init { directory: root.to_string_lossy().into_owned() }),
            ));
            let entered = state.vcs_init_entered.notified();
            tokio::select! {
                _ = entered => {}
                res = &mut req => panic!("init returned before vcs.init was released: {res:?}"),
            }
            // Drop the outer HTTP handler future while POST /api/vcs/init is in flight.
            drop(req);
            // Reservation is still held while the detached vcs.init is running.
            assert!(reserve_git_init(&root).is_err(), "reservation must remain held during in-flight vcs.init");
            state.vcs_init_release.notify_waiters();

            // Wait for the detached task to complete and release the reservation.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                if let Ok(guard) = reserve_git_init(&root) {
                    drop(guard);
                    break;
                }
                assert!(tokio::time::Instant::now() < deadline, "detached git::init did not release reservation");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            assert_eq!(state.vcs_init_calls.load(Ordering::SeqCst), 1);
            assert_eq!(
                worktrees::inventory_revision(&app),
                rev_before + 1,
                "successful detached git::init must invalidate cache exactly once"
            );
            let mut saw_worktrees_changed = false;
            while let crate::events::Next::Frame(frame) = app.events.pop(&stream) {
                let event: Value = serde_json::from_str(&frame).unwrap();
                if event["type"] == "workspace.worktreesChanged" && event["workspaceId"] == id {
                    saw_worktrees_changed = true;
                }
            }
            assert!(saw_worktrees_changed, "detached git::init must still emit workspace.worktreesChanged");
        }
    }

    async fn build_git_fixture(label: &str, repo_dir: &Path) -> (Shared, String, FixtureGuard) {
        let dir = repo_dir.parent().unwrap().to_path_buf();
        let root = dunce::canonicalize(repo_dir).unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native = opencode::Native::test_connection(listener.local_addr().unwrap());
        let stub_root = root.clone();
        let http = tokio::spawn(async move {
            axum::serve(listener, Router::new().fallback(any(fake_native)).with_state(stub_root)).await.unwrap()
        });
        let guard = FixtureGuard { dir: dir.clone(), http };
        let auth = auth::Auth::new(auth::Settings {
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
        let settings =
            settings::Settings::new(settings::document::Location::resolve(dir.join("config.yaml").to_str().unwrap()));
        let app = Arc::new(App::new(
            auth,
            0,
            dir.clone(),
            root.clone(),
            false,
            settings,
            Value::Null,
            native,
            PathBuf::new(),
            None,
            files::watch::Watches::new(tx),
        ));
        let id = Uuid::new_v4();
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id,
            request_id: None,
            path: root.clone(),
            name: Some(label.into()),
            status: "running",
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        });
        (app, id.to_string(), guard)
    }

    #[tokio::test]
    async fn nested_workspace_status_previews_and_actions_address_the_same_file() {
        let _serial = test_git_serial().await;
        let dir = crate::shared::test_dir("git-nested-paths");
        let repo = dir.join("repo");
        let opened = repo.join("pkg");
        let primary = opened.join("item.txt");
        let duplicate = opened.join("pkg/item.txt");
        std::fs::create_dir_all(duplicate.parent().unwrap()).unwrap();
        raw_git(&repo, &["init", "-q"]);
        raw_git(&repo, &["config", "user.name", "test"]);
        raw_git(&repo, &["config", "user.email", "test@example.com"]);
        raw_git(&repo, &["config", "core.autocrlf", "false"]);
        std::fs::write(&primary, "primary\n").unwrap();
        std::fs::write(&duplicate, "duplicate\n").unwrap();
        std::fs::write(repo.join("outside.txt"), "outside\n").unwrap();
        raw_git(&repo, &["add", "."]);
        raw_git(&repo, &["commit", "-qm", "initial"]);
        let head = String::from_utf8(raw_git(&repo, &["rev-parse", "HEAD"])).unwrap();
        let (app, id, _guard) = build_git_fixture("nested", &repo).await;
        {
            let mut inner = app.inner.lock().unwrap();
            let w = &mut inner.workspaces[0];
            w.path = dunce::canonicalize(&opened).unwrap();
            w.location = json!({"directory": w.path});
        }
        std::fs::write(&primary, "edited primary\n").unwrap();
        std::fs::write(&duplicate, "edited duplicate\n").unwrap();
        std::fs::write(repo.join("outside.txt"), "edited outside\n").unwrap();
        let route = || Route((id.clone(), "root".into()));
        raw_git(&repo, &["add", "outside.txt"]);
        let refusal =
            commit(State(app.clone()), route(), Json(Commit { message: "invisible stage".into() })).await.unwrap_err();
        assert_eq!(refusal.0, Status::CONFLICT);
        assert_eq!(raw_git(&repo, &["rev-parse", "HEAD"]), head.as_bytes());
        raw_git(&repo, &["restore", "--staged", "--", "outside.txt"]);
        let (_, status) = response_json(
            status_read::status_with_limits(app.clone(), id.clone(), "root".into(), false, TWO_MIB, 10).await.unwrap(),
        )
        .await;
        let paths: Vec<_> = status.as_array().unwrap().iter().map(|row| row["path"].as_str().unwrap()).collect();
        assert_eq!(paths, ["item.txt", "pkg/item.txt"]);
        let _ = stage(State(app.clone()), route(), Json(Paths { paths: vec![paths[0].into()] })).await.unwrap();
        assert_eq!(raw_git(&repo, &["diff", "--cached", "--name-only"]), b"pkg/item.txt\n");
        let diff = status_read::diff(
            State(app.clone()),
            route(),
            axum::extract::Query(serde_json::from_value(json!({"path": paths[0], "scope": "staged"})).unwrap()),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(diff["before"], "primary\n");
        assert_eq!(diff["after"], "edited primary\n");
        let _ = discard::confirmed_discard(
            State(app.clone()),
            route(),
            Json(discard::ConfirmedDiscard {
                discard: discard::Discard { paths: vec![paths[0].into()], staged: true },
                also_unstaged: Vec::new(),
            }),
        )
        .await
        .unwrap();
        assert_eq!(std::fs::read_to_string(primary).unwrap(), "primary\n");
        assert_eq!(std::fs::read_to_string(duplicate).unwrap(), "edited duplicate\n");
        let preview = history::commit_details(
            State(app),
            Route((id, "root".into(), head.trim().into())),
            axum::extract::Query(serde_json::from_value(json!({"path": "pkg/item.txt"})).unwrap()),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(preview["after"], "primary\n");
    }

    #[tokio::test]
    async fn common_repos_with_include_if_worktree_config_partial_clone_and_alternates_read_cleanly() {
        let _serial = test_git_serial().await;
        let dir = crate::shared::test_dir("git-m4-common-repos");
        let origin_dir = dir.join("origin");
        let clone_dir = dir.join("shared-clone");
        let included = dir.join("conditional.gitconfig");
        let marker = dir.join("filter-executed");
        let gpg_marker = dir.join("gpg-executed");
        std::fs::create_dir_all(&origin_dir).unwrap();

        raw_git(&origin_dir, &["init", "-q"]);
        raw_git(&origin_dir, &["config", "user.name", "test"]);
        raw_git(&origin_dir, &["config", "user.email", "test@example.com"]);
        std::fs::write(origin_dir.join("file.txt"), "hello\n").unwrap();
        std::fs::write(origin_dir.join(".gitattributes"), "*.txt filter=cond -text\n").unwrap();
        raw_git(&origin_dir, &["add", "."]);
        raw_git(&origin_dir, &["commit", "-q", "-m", "initial"]);

        // Create a commit with a synthetic `gpgsig` header so `log.showSignature=true` would invoke `gpg.program`.
        let tree_oid =
            String::from_utf8(raw_git(&origin_dir, &["rev-parse", "HEAD^{tree}"])).unwrap().trim().to_owned();
        let parent_oid = String::from_utf8(raw_git(&origin_dir, &["rev-parse", "HEAD"])).unwrap().trim().to_owned();
        let signed_commit_raw = format!(
            "tree {tree_oid}\nparent {parent_oid}\nauthor test <test@example.com> 1700000000 +0000\ncommitter test <test@example.com> 1700000000 +0000\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n fake\n -----END PGP SIGNATURE-----\n\nsigned commit\n"
        );
        let mut hash_cmd = std::process::Command::new("git");
        hash_cmd
            .arg("-C")
            .arg(&origin_dir)
            .args(["hash-object", "-t", "commit", "-w", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = hash_cmd.spawn().unwrap();
        std::io::Write::write_all(child.stdin.as_mut().unwrap(), signed_commit_raw.as_bytes()).unwrap();
        let hash_out = child.wait_with_output().unwrap();
        assert!(hash_out.status.success(), "{}", String::from_utf8_lossy(&hash_out.stderr));
        let signed_oid = String::from_utf8(hash_out.stdout).unwrap().trim().to_owned();
        raw_git(&origin_dir, &["reset", "--hard", "-q", &signed_oid]);

        // Clone with `--shared` to create `.git/objects/info/alternates`.
        raw_git(&dir, &["clone", "--quiet", "--shared", origin_dir.to_str().unwrap(), clone_dir.to_str().unwrap()]);
        assert!(clone_dir.join(".git/objects/info/alternates").is_file(), "shared clone must create alternates");

        // Add an extra commit ONLY in `origin_dir` after cloning: present in alternates, unreachable from `clone_dir`.
        std::fs::write(origin_dir.join("secret.txt"), "origin-only\n").unwrap();
        raw_git(&origin_dir, &["add", "secret.txt"]);
        raw_git(&origin_dir, &["commit", "-q", "-m", "origin-only"]);
        let origin_only_oid =
            String::from_utf8(raw_git(&origin_dir, &["rev-parse", "HEAD"])).unwrap().trim().to_owned();

        // Configure `includeIf` (with `filter` + `log.showSignature` + executable `gpg.program`),
        // `extensions.worktreeConfig`, `config.worktree` filter, and partial clone promisor.
        let marker_posix = marker.to_string_lossy().replace('\\', "/");
        #[cfg(windows)]
        let fake_gpg = {
            let script = dir.join("fake-gpg.cmd");
            std::fs::write(&script, format!("@echo off\r\necho ran > \"{}\"\r\nexit /b 1\r\n", gpg_marker.display()))
                .unwrap();
            script
        };
        #[cfg(not(windows))]
        let fake_gpg = {
            use std::os::unix::fs::PermissionsExt;
            let script = dir.join("fake-gpg.sh");
            std::fs::write(&script, format!("#!/bin/sh\ntouch \"{}\"\nexit 1\n", gpg_marker.display())).unwrap();
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
            script
        };
        let fake_gpg_posix = fake_gpg.to_string_lossy().replace('\\', "/");
        std::fs::write(
            &included,
            format!(
                "[filter \"cond\"]\n\tclean = sh -c 'touch \"{marker_posix}\" && cat'\n\trequired = true\n[log]\n\tshowSignature = true\n[gpg]\n\tprogram = {fake_gpg_posix}\n"
            ),
        )
        .unwrap();
        let clone_posix = clone_dir.to_string_lossy().replace('\\', "/");
        raw_git(
            &clone_dir,
            &[
                "config",
                &format!("includeIf.gitdir:{clone_posix}/.path"),
                &included.to_string_lossy().replace('\\', "/"),
            ],
        );
        raw_git(&clone_dir, &["config", "extensions.worktreeConfig", "true"]);
        raw_git(
            &clone_dir,
            &["config", "--worktree", "filter.wt.clean", &format!("sh -c 'touch \"{marker_posix}\" && cat'")],
        );
        raw_git(&clone_dir, &["config", "extensions.partialClone", "origin"]);
        raw_git(&clone_dir, &["config", "remote.origin.promisor", "true"]);
        raw_git(&clone_dir, &["config", "user.name", "test"]);
        raw_git(&clone_dir, &["config", "user.email", "test@example.com"]);

        // Positive control for the `includeIf` filter driver via plain `git add`.
        std::fs::write(clone_dir.join("rebased.txt"), "mid\n").unwrap();
        raw_git(&clone_dir, &["add", "rebased.txt"]);
        assert!(marker.exists(), "positive control: plain git add must execute includeIf filter");
        let mid_tree = String::from_utf8(raw_git(&clone_dir, &["write-tree"])).unwrap().trim().to_owned();
        let clone_base_oid = String::from_utf8(raw_git(&clone_dir, &["rev-parse", "HEAD"])).unwrap().trim().to_owned();
        // Create `clone_mid_oid` + `clone_rebased_oid` with `commit-tree` and advance HEAD directly to
        // `clone_rebased_oid`, then reset back: `clone_mid_oid` never enters `HEAD` reflog directly and
        // is reachable ONLY as an ancestor of `clone_rebased_oid` in the `HEAD` reflog.
        let clone_mid_oid = String::from_utf8(raw_git(
            &clone_dir,
            &["commit-tree", &mid_tree, "-p", &clone_base_oid, "-m", "mid-not-in-reflog"],
        ))
        .unwrap()
        .trim()
        .to_owned();
        let clone_rebased_oid = String::from_utf8(raw_git(
            &clone_dir,
            &["commit-tree", &mid_tree, "-p", &clone_mid_oid, "-m", "tip-in-reflog"],
        ))
        .unwrap()
        .trim()
        .to_owned();
        raw_git(&clone_dir, &["reset", "--hard", "-q", &clone_rebased_oid]);
        raw_git(&clone_dir, &["reset", "--hard", "-q", &clone_base_oid]);
        let reflog_entries =
            String::from_utf8(raw_git(&clone_dir, &["log", "--no-show-signature", "-g", "--format=%H", "HEAD"]))
                .unwrap();
        assert!(
            !reflog_entries.lines().any(|line| line.trim() == clone_mid_oid),
            "clone_mid_oid must not be a direct HEAD reflog entry"
        );
        let _ = std::fs::remove_file(&marker);

        std::fs::write(clone_dir.join("file.txt"), "hello updated\n").unwrap();

        let (app, id_str, _guard) = build_git_fixture("m4-common", &clone_dir).await;
        let (_, status) = response_json(
            status_read::status(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
            )
            .await
            .unwrap(),
        )
        .await;
        assert!(
            status.as_array().unwrap().iter().any(|r| r["path"] == "file.txt" && r["unstagedStatus"] == "modified"),
            "status must report modified file.txt: {status}"
        );
        let diff = status_read::diff(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            axum::extract::Query(serde_json::from_value(json!({"path": "file.txt", "scope": "unstaged"})).unwrap()),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(diff["before"], "hello\n");
        assert_eq!(diff["after"], "hello updated\n");
        let hist = history::history(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(hist["commits"].as_array().unwrap().len(), 2);
        let details = history::commit_details(
            State(app.clone()),
            Route((id_str.clone(), "root".into(), signed_oid.clone())),
            axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(details["id"], signed_oid);

        // Pinned pagination anchor AND intermediate ancestor commits from this clone's HEAD reflog stay readable.
        let rebased_hist = history::history(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            axum::extract::Query(serde_json::from_value(json!({"head": clone_rebased_oid})).unwrap()),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(rebased_hist["head"], clone_rebased_oid);
        let mid_details = history::commit_details(
            State(app.clone()),
            Route((id_str.clone(), "root".into(), clone_mid_oid.clone())),
            axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(mid_details["id"], clone_mid_oid);

        // Unreachable commit present only in alternate object store must be rejected on both history routes.
        let alt_hist = history::history(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            axum::extract::Query(serde_json::from_value(json!({"head": origin_only_oid})).unwrap()),
        )
        .await
        .unwrap_err();
        assert_eq!(alt_hist.0, Status::BAD_REQUEST, "unreachable alternate head must be rejected");
        let alt_details = history::commit_details(
            State(app.clone()),
            Route((id_str, "root".into(), origin_only_oid)),
            axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
        )
        .await
        .unwrap_err();
        assert_eq!(alt_details.0, Status::BAD_REQUEST, "unreachable alternate commit must be rejected");

        assert!(!marker.exists(), "passive Git reads must never execute included or worktree filter drivers");
        assert!(!gpg_marker.exists(), "passive Git history reads must never invoke gpg.program via log.showSignature");

        // Positive control: plain `git log` in `clone_dir` DOES execute `fake_gpg` via included `log.showSignature=true`.
        let control =
            std::process::Command::new("git").arg("-C").arg(&clone_dir).args(["log", "-n", "1"]).output().unwrap();
        assert!(control.status.success(), "{}", String::from_utf8_lossy(&control.stderr));
        assert!(gpg_marker.exists(), "positive control must confirm included log.showSignature invokes fake-gpg");

        // Non-alternates repo: pinned pagination anchor after reset (even with reflog expired) stays readable like TS.
        std::fs::write(origin_dir.join("detached.txt"), "v1\n").unwrap();
        raw_git(&origin_dir, &["add", "detached.txt"]);
        raw_git(&origin_dir, &["commit", "-q", "-m", "to-be-rebased"]);
        let origin_rebased_oid =
            String::from_utf8(raw_git(&origin_dir, &["rev-parse", "HEAD"])).unwrap().trim().to_owned();
        raw_git(&origin_dir, &["reset", "--hard", "-q", "HEAD~1"]);
        raw_git(&origin_dir, &["reflog", "expire", "--expire=now", "--all"]);
        let (origin_app, origin_id, _origin_guard) = build_git_fixture("m4-origin", &origin_dir).await;
        let origin_page = history::history(
            State(origin_app),
            Route((origin_id, "root".into())),
            axum::extract::Query(serde_json::from_value(json!({"head": origin_rebased_oid})).unwrap()),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(origin_page["head"], origin_rebased_oid);
    }

    #[tokio::test]
    async fn staging_invalidates_the_browsed_directory_in_another_occurrence() {
        let _serial = test_git_serial().await;
        let dir = crate::shared::test_dir("git-stage-invalidation");
        let repo = dir.join("repo");
        let nested = repo.join("pkg");
        std::fs::create_dir_all(&nested).unwrap();
        raw_git(&repo, &["init", "-q"]);
        std::fs::write(nested.join("item.txt"), "file\n").unwrap();
        let (app, id, _guard) = build_git_fixture("stage-invalidation", &repo).await;
        let nested = dunce::canonicalize(nested).unwrap();
        let second_id = Uuid::new_v4();
        let duplicate_id = Uuid::new_v4();
        {
            let mut store = app.inner.lock().unwrap();
            let mut second = store.workspaces[0].clone();
            let mut duplicate = second.clone();
            duplicate.id = duplicate_id;
            second.id = second_id;
            second.path = nested.clone();
            second.location = json!({"directory": nested});
            store.workspaces.push(second);
            store.workspaces.push(duplicate);
        }
        status_read::status_with_limits(app.clone(), second_id.to_string(), "root".into(), false, TWO_MIB, 10)
            .await
            .unwrap();
        let stream = app.events.subscribe();
        std::fs::write(repo.join(".gitattributes"), "*.txt filter=held\n").unwrap();
        raw_git(&repo, &["config", "filter.held.required", "true"]);
        raw_git(
            &repo,
            &[
                "config",
                "filter.held.clean",
                "sh -c 'touch .git/stage-started; while ! test -f .git/stage-release; do sleep 0.02; done; cat'",
            ],
        );
        let stage_task = tokio::spawn(stage(
            State(app.clone()),
            Route((id.clone(), "root".into())),
            Json(Paths { paths: vec!["pkg/item.txt".into()] }),
        ));
        let started = tokio::time::timeout(Duration::from_secs(30), async {
            while !repo.join(".git/stage-started").exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        if started.is_ok() {
            let mut store = app.inner.lock().unwrap();
            let index = store.workspaces.iter().position(|workspace| workspace.id.to_string() == id).unwrap();
            app.remove(&mut store, index, true);
        }
        std::fs::write(repo.join(".git/stage-release"), "").unwrap();
        started.expect("Git add entered the admitted clean filter");
        let _ = stage_task.await.unwrap().unwrap();
        let mut received = false;
        let mut received_without_inventory = false;
        while let crate::events::Next::Frame(frame) = app.events.pop(&stream) {
            let event: Value = serde_json::from_str(&frame).unwrap();
            if event["type"] == "workspace.filesChanged" && event["workspaceId"] == second_id.to_string() {
                assert_eq!(event["changes"][0]["directory"], json!(nested));
                received = true;
            }
            if event["type"] == "workspace.filesChanged" && event["workspaceId"] == duplicate_id.to_string() {
                assert_eq!(event["changes"][0]["directory"], json!(dunce::canonicalize(&repo).unwrap()));
                received_without_inventory = true;
            }
        }
        assert!(received, "the second occurrence must receive a checkout invalidation");
        assert!(received_without_inventory, "identical folders need no cached projection");
    }

    #[tokio::test]
    async fn stage_and_unstage_handle_more_than_256_paths_above_16kb() {
        let _serial = test_git_serial().await;
        let dir = crate::shared::test_dir("git-m13-many-paths");
        let repo_dir = dir.join("repo");
        let nested = repo_dir.join("deeply_nested_directory_segment_for_path_budget_testing");
        std::fs::create_dir_all(&nested).unwrap();
        raw_git(&repo_dir, &["init", "-q"]);
        raw_git(&repo_dir, &["config", "user.name", "test"]);
        raw_git(&repo_dir, &["config", "user.email", "test@example.com"]);

        let mut file_paths = Vec::with_capacity(320);
        for i in 0..320 {
            let rel = format!("deeply_nested_directory_segment_for_path_budget_testing/item_{i:04}.txt");
            std::fs::write(repo_dir.join(&rel), format!("v1-{i}\n")).unwrap();
            file_paths.push(rel);
        }
        assert!(file_paths.len() > 256);
        assert!(file_paths.iter().map(String::len).sum::<usize>() > 16_000);

        let (app, id_str, _guard) = build_git_fixture("m13-many", &repo_dir).await;

        // 1. Stage > 256 paths (> 16 KiB total) without HEAD.
        assert_eq!(
            stage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: file_paths.clone() }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        let staged = String::from_utf8(raw_git(&repo_dir, &["ls-files", "--cached"])).unwrap();
        assert_eq!(staged.lines().count(), 320);

        // 2. Unstage > 256 paths without HEAD (`git rm --cached --pathspec-from-file=-`).
        assert_eq!(
            unstage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: file_paths.clone() }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        assert!(raw_git(&repo_dir, &["ls-files", "--cached"]).is_empty());

        // 3. Re-stage, commit, modify all 320, re-stage, and unstage with HEAD (`git restore --staged --pathspec-from-file=-`).
        assert_eq!(
            stage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: file_paths.clone() })
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        assert_eq!(
            commit(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Commit { message: "add 320 files".into() }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        for (i, rel) in file_paths.iter().enumerate() {
            std::fs::write(repo_dir.join(rel), format!("v2-{i}\n")).unwrap();
        }
        assert_eq!(
            stage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: file_paths.clone() })
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        let staged_diff = String::from_utf8(raw_git(&repo_dir, &["diff", "--cached", "--name-only"])).unwrap();
        assert_eq!(staged_diff.lines().count(), 320);

        assert_eq!(
            unstage(State(app.clone()), Route((id_str, "root".into())), Json(Paths { paths: file_paths }))
                .await
                .unwrap()
                .0["ok"],
            true
        );
        let staged_after = String::from_utf8(raw_git(&repo_dir, &["diff", "--cached", "--name-only"])).unwrap();
        assert!(staged_after.is_empty(), "all 320 modified files must be unstaged");
    }

    #[tokio::test]
    async fn bounded_status_signals_entry_and_byte_truncation_without_failing() {
        let _serial = test_git_serial().await;
        let dir = crate::shared::test_dir("git-m9-bounded-status");
        let repo_dir = dir.join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        raw_git(&repo_dir, &["init", "-q"]);
        raw_git(&repo_dir, &["config", "user.name", "test"]);
        raw_git(&repo_dir, &["config", "user.email", "test@example.com"]);
        std::fs::write(repo_dir.join("base.txt"), "v1\n").unwrap();
        raw_git(&repo_dir, &["add", "base.txt"]);
        raw_git(&repo_dir, &["commit", "-q", "-m", "initial"]);

        std::fs::write(repo_dir.join("base.txt"), "v2\n").unwrap();
        raw_git(&repo_dir, &["add", "base.txt"]);
        for i in 0..8 {
            std::fs::write(repo_dir.join(format!("extra_untracked_file_{i:02}.txt")), format!("line-{i}\n")).unwrap();
        }
        let (app, id_str, _guard) = build_git_fixture("m9-bounded", &repo_dir).await;

        // 1. Below limits: full array, no truncation header.
        let (headers_full, rows_full) = response_json(
            status_read::status(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                axum::extract::Query(serde_json::from_value(json!({})).unwrap()),
            )
            .await
            .unwrap(),
        )
        .await;
        assert!(headers_full.get(status_read::TRUNCATED_HEADER).is_none());
        assert_eq!(rows_full.as_array().unwrap().len(), 9);

        // 2. Entry cap exceeded: returns 200 with bounded array + truncation headers.
        let (headers_entries, rows_entries) = response_json(
            status_read::status_with_limits(app.clone(), id_str.clone(), "root".into(), false, TWO_MIB, 3)
                .await
                .unwrap(),
        )
        .await;
        assert_eq!(headers_entries.get(status_read::TRUNCATED_HEADER).and_then(|v| v.to_str().ok()), Some("1"));
        assert_eq!(headers_entries.get(status_read::LIMIT_HEADER).and_then(|v| v.to_str().ok()), Some("3"));
        let arr_entries = rows_entries.as_array().unwrap();
        assert_eq!(arr_entries.len(), 3);
        assert!(
            arr_entries.iter().any(|r| r["path"] == "base.txt" && r["stagedStatus"] == "modified"),
            "staged entry must be preserved within entry cap: {rows_entries}"
        );

        // 3. Byte cap exceeded: returns 200 with complete NUL-bounded records + truncation header.
        let (headers_bytes, rows_bytes) = response_json(
            status_read::status_with_limits(
                app.clone(),
                id_str,
                "root".into(),
                false,
                40,
                status_read::MAX_STATUS_ENTRIES,
            )
            .await
            .unwrap(),
        )
        .await;
        assert_eq!(headers_bytes.get(status_read::TRUNCATED_HEADER).and_then(|v| v.to_str().ok()), Some("1"));
        let arr_bytes = rows_bytes.as_array().unwrap();
        assert!(!arr_bytes.is_empty(), "bounded byte prefix must still return complete entries");
        assert!(
            arr_bytes.iter().all(|r| r["path"].as_str().is_some_and(|p| p == "base.txt" || p.ends_with(".txt"))),
            "no truncated half-filenames may be emitted: {rows_bytes}"
        );
    }

    #[tokio::test]
    async fn stage_and_unstage_admit_gitlink_submodules_and_refuse_ordinary_directories() {
        let _serial = test_git_serial().await;
        let dir = crate::shared::test_dir("git-m10-gitlinks");
        let repo_dir = dir.join("repo");
        let sub_top = repo_dir.join("submod");
        let sub_nested = repo_dir.join("vendor").join("submod");
        let plain_dir = repo_dir.join("plain-dir");
        std::fs::create_dir_all(&sub_top).unwrap();
        std::fs::create_dir_all(&sub_nested).unwrap();
        std::fs::create_dir_all(&plain_dir).unwrap();

        let init_sub = |path: &Path, tag: &str| -> String {
            raw_git(path, &["init", "-q"]);
            raw_git(path, &["config", "user.name", "test"]);
            raw_git(path, &["config", "user.email", "test@example.com"]);
            std::fs::write(path.join("s.txt"), format!("{tag}-1\n")).unwrap();
            raw_git(path, &["add", "s.txt"]);
            raw_git(path, &["commit", "-q", "-m", "sub v1"]);
            String::from_utf8(raw_git(path, &["rev-parse", "HEAD"])).unwrap().trim().to_owned()
        };
        let top_v1 = init_sub(&sub_top, "top");
        let nested_v1 = init_sub(&sub_nested, "nested");

        raw_git(&repo_dir, &["init", "-q"]);
        raw_git(&repo_dir, &["config", "user.name", "test"]);
        raw_git(&repo_dir, &["config", "user.email", "test@example.com"]);
        std::fs::write(repo_dir.join("note.txt"), "v1\n").unwrap();
        std::fs::write(plain_dir.join("child.txt"), "plain\n").unwrap();
        raw_git(&repo_dir, &["add", "note.txt", "plain-dir/child.txt"]);
        raw_git(&repo_dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{top_v1},submod")]);
        raw_git(&repo_dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{nested_v1},vendor/submod")]);

        let (app, id_str, _guard) = build_git_fixture("m10-gitlinks", &repo_dir).await;
        let advance_sub = |path: &Path, tag: &str| -> String {
            std::fs::write(path.join("s.txt"), format!("{tag}\n")).unwrap();
            raw_git(path, &["add", "s.txt"]);
            raw_git(path, &["commit", "-q", "-m", tag]);
            String::from_utf8(raw_git(path, &["rev-parse", "HEAD"])).unwrap().trim().to_owned()
        };
        let index_oid = |rel: &str| -> String {
            let line = String::from_utf8(raw_git(&repo_dir, &["ls-files", "--stage", "--", rel])).unwrap();
            line.split_whitespace().nth(1).unwrap().to_owned()
        };

        // 1. Unborn HEAD: staging a tracked 160000 index gitlink updates its OID cleanly.
        let top_v1 = advance_sub(&sub_top, "top-1b");
        assert_eq!(
            stage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: vec!["submod".into()] }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        assert_eq!(index_oid("submod"), top_v1);

        // Create initial commit so both gitlinks are in HEAD.
        raw_git(&repo_dir, &["commit", "-q", "-m", "initial with gitlinks"]);

        // Advance both submodules and modify note.txt.
        let top_v2 = advance_sub(&sub_top, "top-2");
        let nested_v2 = advance_sub(&sub_nested, "nested-2");
        std::fs::write(repo_dir.join("note.txt"), "v2\n").unwrap();

        // 2. Ordinary directory and parent folder of a nested gitlink remain refused without staging batch siblings.
        for bad_dir in ["plain-dir", "vendor"] {
            let err = stage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: vec!["note.txt".into(), bad_dir.into()] }),
            )
            .await
            .unwrap_err();
            assert_eq!(err.0, Status::BAD_REQUEST, "{bad_dir} must be refused");
            assert_eq!(err.1.0["error"], "Staging requires individual files");
        }
        assert!(
            raw_git(&repo_dir, &["diff", "--cached", "--name-only"]).is_empty(),
            "refused batch must not stage sibling note.txt"
        );
        for git_path in [".git", "vendor/.git"] {
            let err = stage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: vec![git_path.into()] }),
            )
            .await
            .unwrap_err();
            assert_eq!(err.0, Status::BAD_REQUEST, "{git_path} must be refused");
        }

        // 3. Batch stage admitting top-level + nested 160000 gitlinks alongside a regular file.
        assert_eq!(
            stage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: vec!["submod".into(), "vendor/submod".into(), "note.txt".into()] }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        assert_eq!(index_oid("submod"), top_v2);
        assert_eq!(index_oid("vendor/submod"), nested_v2);

        // 4. Batch unstage restores both gitlinks and note.txt to HEAD.
        assert_eq!(
            unstage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: vec!["submod".into(), "vendor/submod".into(), "note.txt".into()] }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        assert_eq!(index_oid("submod"), top_v1);
        assert_eq!(index_oid("vendor/submod"), nested_v1);
        assert!(raw_git(&repo_dir, &["diff", "--cached", "--name-only"]).is_empty());

        // 5. Gitlink removed from index and turned into an ordinary directory (no `.git`) is refused
        //    on `stage` even while `HEAD` still holds 160000, while `unstage` still restores the HEAD gitlink.
        raw_git(&repo_dir, &["rm", "--cached", "-f", "--quiet", "--", "vendor/submod"]);
        assert!(raw_git(&repo_dir, &["ls-files", "--stage", "--", "vendor/submod"]).is_empty());
        std::fs::remove_dir_all(sub_nested.join(".git")).unwrap();
        std::fs::write(sub_nested.join("ordinary.txt"), "plain-file\n").unwrap();
        let converted_err = stage(
            State(app.clone()),
            Route((id_str.clone(), "root".into())),
            Json(Paths { paths: vec!["note.txt".into(), "vendor/submod".into()] }),
        )
        .await
        .unwrap_err();
        assert_eq!(converted_err.0, Status::BAD_REQUEST);
        assert_eq!(converted_err.1.0["error"], "Staging requires individual files");
        assert!(
            raw_git(&repo_dir, &["ls-files", "--stage", "--", "vendor/submod"]).is_empty(),
            "converted ordinary directory must not be recursively staged"
        );
        assert_eq!(
            unstage(
                State(app.clone()),
                Route((id_str.clone(), "root".into())),
                Json(Paths { paths: vec!["vendor/submod".into()] }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        assert_eq!(index_oid("vendor/submod"), nested_v1);

        // 6. Newly added index-only gitlink (not in HEAD) is unstaged cleanly via `git restore --staged`.
        let sub_extra = repo_dir.join("extra-sub");
        std::fs::create_dir_all(&sub_extra).unwrap();
        let extra_v1 = init_sub(&sub_extra, "extra");
        raw_git(&repo_dir, &["update-index", "--add", "--cacheinfo", &format!("160000,{extra_v1},extra-sub")]);
        assert_eq!(index_oid("extra-sub"), extra_v1);
        assert_eq!(
            unstage(
                State(app.clone()),
                Route((id_str, "root".into())),
                Json(Paths { paths: vec!["extra-sub".into()] }),
            )
            .await
            .unwrap()
            .0["ok"],
            true
        );
        assert!(raw_git(&repo_dir, &["ls-files", "--stage", "--", "extra-sub"]).is_empty());
    }
}
