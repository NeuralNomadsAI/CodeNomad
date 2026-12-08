//! Workspace-scoped filtering, shared end-to-end budgeting, and checkout-revocation publication
//! guards for `GET /api/session/active`.
pub(crate) mod activity;
pub(crate) mod cached;
use std::{
    collections::{HashMap, HashSet},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use axum::{
    body::{Body, Bytes},
    http::{StatusCode as Status, header},
    response::{IntoResponse, Response},
};
use futures_util::{StreamExt, stream};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::opencode::{Endpoint, read_json, upstream_error};
use crate::{App, Error, Shared, Workspace, error, not_found};

const MAX_PROXY_JSON_BYTES: usize = 8 * 1024 * 1024;
/// Total end-to-end budget for `/api/session/active`, strictly below Rune client's 45s traversal
/// timeout (`crates/codenomad-client/src/catalog.rs`) while strictly exceeding worktree
/// `SCAN_TIMEOUT` (30s) so cold 200+ worktree inventories finish and publish a verified first page.
const ACTIVE_TOTAL_BUDGET: Duration = Duration::from_secs(38);
/// Tail reserve inside `ACTIVE_TOTAL_BUDGET` dedicated to placement recheck and final proof guards.
const ACTIVE_PUBLICATION_RESERVE: Duration = Duration::from_secs(5);
/// Sub-reserve inside `ACTIVE_PUBLICATION_RESERVE` for the final physical proof pass.
const ACTIVE_FINAL_PROOF_RESERVE: Duration = Duration::from_secs(3);
const PAGINATED_PAGE_BUDGET: Duration = Duration::from_secs(10);
const ACTIVE_PAGE_LIMIT: usize = 64;
const ACTIVE_BATCH_MIN: usize = 16;
const ACTIVE_MOVE_RECHECK_BUDGET: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
pub(crate) struct ActiveBudgets {
    pub total: Duration,
    pub publication_reserve: Duration,
    pub final_proof_reserve: Duration,
    pub page: Duration,
}

#[derive(Clone, Copy)]
pub(super) struct ActiveDeadline {
    pub total: tokio::time::Instant,
    pub filter: tokio::time::Instant,
    pub placement: tokio::time::Instant,
    pub page_budget: Duration,
}

pub(super) fn start_deadline(workspace_id: uuid::Uuid) -> ActiveDeadline {
    let budgets = current_budgets(workspace_id);
    let now = tokio::time::Instant::now();
    let total = now + budgets.total;
    let filter = total.checked_sub(budgets.publication_reserve).unwrap_or(now);
    let placement = total.checked_sub(budgets.final_proof_reserve).unwrap_or(filter);
    ActiveDeadline { total, filter, placement, page_budget: budgets.page }
}

impl Default for ActiveBudgets {
    fn default() -> Self {
        Self {
            total: ACTIVE_TOTAL_BUDGET,
            publication_reserve: ACTIVE_PUBLICATION_RESERVE,
            final_proof_reserve: ACTIVE_FINAL_PROOF_RESERVE,
            page: PAGINATED_PAGE_BUDGET,
        }
    }
}

#[cfg(test)]
static TEST_BUDGETS: std::sync::LazyLock<std::sync::Mutex<HashMap<uuid::Uuid, ActiveBudgets>>> =
    std::sync::LazyLock::new(Default::default);
#[cfg(test)]
type ProofHook = Arc<dyn Fn(&str) + Send + Sync>;
#[cfg(test)]
static TEST_PROOF_HOOK: std::sync::LazyLock<std::sync::Mutex<HashMap<uuid::Uuid, ProofHook>>> =
    std::sync::LazyLock::new(Default::default);

#[cfg(test)]
pub(crate) fn set_test_budgets(workspace_id: uuid::Uuid, override_budgets: Option<ActiveBudgets>) {
    let mut map = TEST_BUDGETS.lock().unwrap();
    match override_budgets {
        Some(b) => {
            map.insert(workspace_id, b);
        }
        None => {
            map.remove(&workspace_id);
        }
    }
}

#[cfg(test)]
pub(crate) fn set_test_proof_hook(workspace_id: uuid::Uuid, hook: Option<ProofHook>) {
    let mut map = TEST_PROOF_HOOK.lock().unwrap();
    match hook {
        Some(h) => {
            map.insert(workspace_id, h);
        }
        None => {
            map.remove(&workspace_id);
        }
    }
}

fn current_budgets(workspace_id: uuid::Uuid) -> ActiveBudgets {
    #[cfg(test)]
    if let Some(&custom) = TEST_BUDGETS.lock().unwrap().get(&workspace_id) {
        return custom;
    }
    #[cfg(not(test))]
    let _ = workspace_id;
    ActiveBudgets::default()
}

fn run_proof_hook(workspace_id: uuid::Uuid, directory: &str) {
    #[cfg(test)]
    {
        let hook = TEST_PROOF_HOOK.lock().unwrap().get(&workspace_id).cloned();
        if let Some(hook) = hook {
            hook(directory);
        }
    }
    #[cfg(not(test))]
    let _ = (workspace_id, directory);
}

struct ActiveCheckoutGuard {
    _watcher: RecommendedWatcher,
    revoked: Arc<AtomicBool>,
    notify: Arc<Notify>,
    fences: Vec<Arc<AtomicBool>>,
}

impl ActiveCheckoutGuard {
    fn arm(proofs: &[crate::worktrees::OwnedProof]) -> Result<Self, ()> {
        Self::arm_with_paths(proofs, Vec::new())
    }

    fn arm_with_paths(proofs: &[crate::worktrees::OwnedProof], ancestors: Vec<PathBuf>) -> Result<Self, ()> {
        let mut fences = Vec::new();
        let mut watch_paths = Vec::new();
        for proof in proofs {
            for dir in proof.fence_directories() {
                fences.push(crate::worktrees::fence::capture_display(&dir));
            }
            for path in proof.watch_paths() {
                if !watch_paths.iter().any(|existing| existing == &path) {
                    watch_paths.push(path);
                }
            }
        }
        let revoked = Arc::new(AtomicBool::new(false));
        let notify = Arc::new(Notify::new());
        let watched_targets: Arc<Vec<PathBuf>> = Arc::new(watch_paths.clone());
        for path in &ancestors {
            if !watch_paths.contains(path) {
                watch_paths.push(path.clone());
            }
        }
        let revoked_cb = Arc::clone(&revoked);
        let notify_cb = Arc::clone(&notify);
        let mut watcher = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
            let trigger = match res {
                Err(_) => true,
                Ok(event) => {
                    is_checkout_revocation_event(&event, &watched_targets)
                        || (matches!(
                            event.kind,
                            EventKind::Create(_)
                                | EventKind::Remove(_)
                                | EventKind::Modify(notify::event::ModifyKind::Name(_))
                        ) && event.paths.iter().any(|path| ancestors.contains(path)))
                }
            };
            if trigger {
                revoked_cb.store(true, Ordering::Release);
                notify_cb.notify_waiters();
            }
        })
        .map_err(|_| ())?;
        for path in &watch_paths {
            watcher.watch(path, RecursiveMode::NonRecursive).map_err(|_| ())?;
        }
        Ok(Self { _watcher: watcher, revoked, notify, fences })
    }

    fn fences_tripped(&self) -> bool {
        self.fences.iter().any(|f| !f.load(Ordering::Acquire))
    }

    fn was_revoked(&self) -> bool {
        self.revoked.load(Ordering::Acquire)
    }

    fn is_tripped(&self) -> bool {
        self.was_revoked() || self.fences_tripped()
    }
}

fn is_checkout_revocation_event(event: &notify::Event, watched_roots: &[PathBuf]) -> bool {
    if matches!(event.kind, EventKind::Any | EventKind::Other) || event.paths.is_empty() {
        return true;
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    let structural = matches!(event.kind, EventKind::Remove(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)));
    event.paths.iter().any(|path| {
        let parent_watched = path.parent().is_some_and(|parent| watched_roots.iter().any(|root| root == parent));
        let git_or_admin_entry = parent_watched
            && path.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
                matches!(
                    name,
                    ".git" | "gitdir" | "commondir" | "HEAD" | "config" | "config.worktree" | "objects" | "refs"
                )
            });
        let watched_dir_changed = watched_roots.iter().any(|root| root == path);
        let admin_dir_removed_or_renamed = structural
            && parent_watched
            && path.parent().is_some_and(|p| p.file_name().is_some_and(|n| n == "worktrees"));
        git_or_admin_entry || watched_dir_changed || admin_dir_removed_or_renamed
    })
}

#[cfg(test)]
#[test]
fn active_sessions_checkout_markers_only_revoke_the_watched_checkout() {
    let git = PathBuf::from("fixture").join("project").join(".git");
    let modification = |path| {
        notify::Event::new(EventKind::Modify(notify::event::ModifyKind::Data(notify::event::DataChange::Content)))
            .add_path(path)
    };
    assert!(is_checkout_revocation_event(&modification(git.join("config")), std::slice::from_ref(&git)));
    assert!(!is_checkout_revocation_event(&modification(PathBuf::from("fixture").join("config")), &[git],));
}

async fn workspace_closed_guard(app: Shared, id: String, ws_id: uuid::Uuid, ws_path: PathBuf) {
    loop {
        let notified = app.workspace_closed.notified();
        if !app.workspace(&id).is_ok_and(|current| current.id == ws_id && current.path == ws_path) {
            return;
        }
        notified.await;
    }
}

async fn session_location_at(app: &App, endpoint: &Arc<Endpoint>, sid: &str) -> Result<Option<String>, Error> {
    // A speculative point-read failure belongs to the scan result, not a user-facing error per ID.
    crate::automation::diagnostics::suppress(crate::opencode::session_location_at(app, endpoint, sid)).await
}

/// One fresh native page can supply placements for many active sessions. A missing row
/// supplies no evidence; only the exact lookup can settle an ID outside this bounded page.
async fn recent_placements(
    app: &App,
    endpoint: &Endpoint,
    count: usize,
    deadline: tokio::time::Instant,
) -> HashMap<String, String> {
    let read = async {
        if count < ACTIVE_BATCH_MIN {
            return None;
        }
        let reply = app
            .native
            .client
            .get(endpoint.url.join("/api/session").ok()?)
            .basic_auth("opencode", Some(&endpoint.password))
            .query(&[("limit", "100"), ("order", "desc")])
            .send()
            .await
            .ok()?
            .error_for_status()
            .ok()?;
        let page = read_json(reply, 2 * 1024 * 1024).await.ok()?;
        let rows = page["data"].as_array().filter(|rows| rows.len() <= 100)?;
        let mut placements = HashMap::with_capacity(rows.len());
        let mut seen = HashSet::with_capacity(rows.len());
        for row in rows {
            let id = row["id"].as_str()?;
            if !crate::opencode::valid_id(id) || !seen.insert(id) {
                return None;
            }
            if row["location"].get("workspaceID").is_none()
                && let Some(directory) = row["location"]["directory"].as_str()
            {
                placements.insert(id.to_owned(), directory.to_owned());
            }
        }
        Some(placements)
    };
    let budget = deadline.min(tokio::time::Instant::now() + Duration::from_secs(3));
    tokio::time::timeout_at(budget, read).await.ok().flatten().unwrap_or_default()
}

async fn confirm_placement_batch(
    app: &App,
    endpoint: &Arc<Endpoint>,
    active_paginated: bool,
    deadline: tokio::time::Instant,
    targets: Vec<(String, String)>,
) -> HashSet<String> {
    let placements =
        if active_paginated { recent_placements(app, endpoint, targets.len(), deadline).await } else { HashMap::new() };
    let mut checks = stream::iter(targets.into_iter().map(|(sid, expected_dir)| {
        let listed = placements.get(&sid).cloned();
        async move {
            let matches = match listed {
                Some(dir) => dir == expected_dir,
                None => matches!(session_location_at(app, endpoint, &sid).await, Ok(Some(dir)) if dir == expected_dir),
            };
            (sid, matches)
        }
    }))
    .buffer_unordered(8);
    let mut confirmed = HashSet::new();
    while let Ok(Some((sid, matches))) = tokio::time::timeout_at(deadline, checks.next()).await {
        if matches {
            confirmed.insert(sid);
        }
    }
    confirmed
}

#[derive(Default)]
struct ActiveDirectoryProofs {
    // Share positive proofs only within this read. Publication revalidates the
    // physical checkout and each session's native placement separately.
    directories: std::sync::Mutex<HashMap<String, Arc<tokio::sync::OnceCell<crate::worktrees::OwnedProof>>>>,
}

impl ActiveDirectoryProofs {
    async fn lookup(
        &self,
        app: &App,
        workspace: &Workspace,
        directory: &str,
    ) -> Result<Option<crate::worktrees::OwnedProof>, ()> {
        let proof = self.directories.lock().unwrap().entry(directory.to_owned()).or_default().clone();
        match proof
            .get_or_try_init(|| async {
                match crate::worktrees::owns_proof(app, workspace, directory).await {
                    Ok(Some(proof)) => Ok(proof),
                    unavailable => Err(unavailable),
                }
            })
            .await
        {
            Ok(proof) => Ok(Some(proof.clone())),
            Err(unavailable) => unavailable,
        }
    }
}

/// Establishes whether any session ID whose `/api/session/{id}` lookup failed belongs to this
/// workspace by reading the workspace's authoritative session list (`?project=` for Git or
/// `?directory=` for confirmed non-Git). Returns `Ok(true)` if an owned session failed
/// lookup, `Ok(false)` if every failed ID is proven foreign, or `Err(())` when ownership cannot be
/// positively established (caller must fail closed).
async fn resolve_failed_active_lookups(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<Endpoint>,
    failed_ids: &[String],
    deadline: tokio::time::Instant,
) -> Result<bool, ()> {
    if failed_ids.is_empty() {
        return Ok(false);
    }
    let rev_before = app.session_placement_snapshot();
    let hit = tokio::time::timeout_at(
        deadline,
        crate::worktrees::linked::http_read(app, workspace, crate::worktrees::linked::ReadMode::Validated),
    )
    .await
    .map_err(|_| ())?
    .map_err(|_| ())?;

    enum ScopeQuery {
        Project(String),
        Directory(String),
    }

    let scope_query = match hit.snapshot {
        crate::worktrees::linked::HttpSnapshot::Git(cat) => {
            if !workspace.location["project"]["id"].as_str().is_none_or(|p| p == cat.project.as_str()) {
                return Err(());
            }
            if hit.from_cache {
                let c = Arc::clone(&cat);
                let opened = workspace.path.clone();
                let live =
                    tokio::time::timeout_at(deadline, tokio::task::spawn_blocking(move || c.root_live_for(&opened)))
                        .await
                        .ok()
                        .and_then(Result::ok)
                        .unwrap_or(false);
                if !live {
                    return Err(());
                }
            }
            ScopeQuery::Project(cat.project.clone())
        }
        crate::worktrees::linked::HttpSnapshot::NonGit => {
            if !tokio::time::timeout_at(deadline, crate::worktrees::confirmed_non_git_root(&workspace.path))
                .await
                .unwrap_or(false)
            {
                return Err(());
            }
            let dir = workspace.location["directory"].as_str().ok_or(())?.to_owned();
            ScopeQuery::Directory(dir)
        }
        crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(()),
    };

    let targets: HashSet<&str> = failed_ids.iter().map(String::as_str).collect();
    let mut cursor: Option<String> = None;
    let mut seen_cursors: HashSet<String> = HashSet::new();
    let mut total_rows = 0usize;
    let url = endpoint.url.join("/api/session").map_err(|_| ())?;

    for _ in 0..1000 {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() || !app.native.current(endpoint) {
            return Err(());
        }
        let mut req = app.native.client.get(url.clone()).basic_auth("opencode", Some(&endpoint.password));
        if let Some(ref c) = cursor {
            req = req.query(&[("cursor", c.as_str())]);
        } else {
            match &scope_query {
                ScopeQuery::Project(project) => {
                    req = req.query(&[("project", project.as_str()), ("limit", "100"), ("order", "asc")]);
                }
                ScopeQuery::Directory(dir) => {
                    // Native `session.list` filters on literal `directory` (not `location[directory]`).
                    req = req.query(&[("directory", dir.as_str()), ("limit", "100"), ("order", "asc")]);
                }
            }
        }
        let response = tokio::time::timeout(remaining, req.send()).await.map_err(|_| ())?.map_err(|_| ())?;
        if !response.status().is_success() {
            return Err(());
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(());
        }
        let page = tokio::time::timeout(remaining, read_json(response, 2 * 1024 * 1024))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())?;
        let rows = page["data"].as_array().filter(|r| r.len() <= 100).ok_or(())?;
        for row in rows {
            let sid = row["id"].as_str().filter(|s| crate::opencode::valid_id(s)).ok_or(())?;
            if let ScopeQuery::Project(ref project) = scope_query
                && row["projectID"].as_str() != Some(project.as_str())
            {
                return Err(());
            }
            total_rows += 1;
            if total_rows > 100_000 {
                return Err(());
            }
            if targets.contains(sid) {
                if row["location"].get("workspaceID").is_some() {
                    continue;
                }
                let row_dir = row["location"]["directory"].as_str().ok_or(())?;
                match tokio::time::timeout_at(deadline, crate::worktrees::owns_proof(app, workspace, row_dir)).await {
                    Ok(Ok(Some(_))) => return Ok(true),
                    Ok(Ok(None)) => continue,
                    Ok(Err(())) | Err(_) => return Err(()),
                }
            }
        }
        let page_cursor = page["cursor"].as_object().ok_or(())?;
        cursor = match page_cursor.get("next") {
            None | Some(Value::Null) => {
                if !app.native.current(endpoint) || app.session_placement_changed_since(rev_before, failed_ids) {
                    return Err(());
                }
                return Ok(false);
            }
            Some(Value::String(next))
                if !rows.is_empty() && !next.is_empty() && next.len() <= 8192 && seen_cursors.insert(next.clone()) =>
            {
                Some(next.clone())
            }
            _ => return Err(()),
        };
    }
    Err(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn handle_active_sessions(
    app: Shared,
    id: String,
    workspace: Workspace,
    endpoint: Arc<Endpoint>,
    principal: crate::auth::Principal,
    response: reqwest::Response,
    active_after: Option<String>,
    active_paginated: bool,
    deadlines: ActiveDeadline,
) -> Result<Response, Error> {
    let total_deadline = deadlines.total;
    let filter_deadline = deadlines.filter;
    let placement_deadline = deadlines.placement;
    let active_stream = active_paginated.then(|| app.active_stream());

    let ws_closed = || workspace_closed_guard(app.clone(), id.clone(), workspace.id, workspace.path.clone());

    // 1. Read upstream response within the shared end-to-end filter deadline.
    let mut native: Value = tokio::select! {
        biased;
        _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
        _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
        _ = ws_closed() => return Err(not_found()),
        body = tokio::time::timeout_at(filter_deadline, read_json(response, MAX_PROXY_JSON_BYTES)) => {
            body.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?
        }
    };
    if let Some(stream) = active_stream {
        return cached::project(app, workspace, endpoint, principal, native, active_after.as_deref(), stream);
    }

    enum ActiveOutcome {
        Owned(crate::worktrees::OwnedProof),
        Foreign,
        LookupFailed,
        Uncertain,
    }

    let active = native["data"].as_object_mut().ok_or_else(|| upstream_error())?;
    let mut ids: Vec<String> = active.keys().cloned().collect();
    ids.sort();
    let mut had_unresolved = false;
    let prefix_cursor_guard: Option<(String, u64)> = if let Some(token) = active_after.as_deref() {
        let Some((after, prefix_rev)) = app.resolve_active_cursor(workspace.id, token) else {
            return Err(error(Status::BAD_REQUEST, "Invalid active session cursor"));
        };
        if app.session_placement_changed_at_or_before(prefix_rev, &after) {
            had_unresolved = true;
        }
        active.retain(|sid, _| sid.as_str() > after.as_str());
        ids.retain(|sid| sid.as_str() > after.as_str());
        Some((after, prefix_rev))
    } else {
        None
    };

    // 2. Filter daemon-wide active sessions to workspace-owned sessions within `filter_deadline`.
    //    Capture the placement revision BEFORE classification so sessions that start foreign and
    //    move into this workspace mid-scan cannot be silently omitted or skipped past a cursor.
    let scan_placement_rev = app.session_placement_snapshot();
    let mut foreign_rev = scan_placement_rev;
    let mut page_deadline = filter_deadline;
    let mut page_budget_armed = false;
    let total_ids = ids.len();
    let mut checked_count = 0usize;
    let mut checked = vec![false; total_ids];
    let mut prefix = 0;
    let directory_proofs = ActiveDirectoryProofs::default();
    let mut owned_proofs: HashMap<String, crate::worktrees::OwnedProof> = HashMap::new();
    let mut foreign_ids: Vec<String> = Vec::new();
    let mut failed_lookup_ids: Vec<String> = Vec::new();
    let mut cursor_sid: Option<String> = None;
    {
        let placements = if active_paginated {
            tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
                _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                _ = ws_closed() => return Err(not_found()),
                listed = recent_placements(&app, &endpoint, total_ids, filter_deadline) => listed,
            }
        } else {
            HashMap::new()
        };
        let mut check_order: Vec<_> = (0..ids.len()).collect();
        if !placements.is_empty() {
            // Spend the first slots on usable bulk evidence. The checked prefix
            // below stays in cursor order, even when point reads start later.
            check_order.sort_by_key(|&index| !placements.contains_key(&ids[index]));
        }
        let mut checks = stream::iter(check_order.into_iter().map(|index| {
            let sid = ids[index].clone();
            let app = &app;
            let workspace = &workspace;
            let endpoint = &endpoint;
            let directory_proofs = &directory_proofs;
            let listed = placements.get(&sid).cloned();
            async move {
                let location = match listed {
                    Some(dir) => Ok(Some(dir)),
                    None => session_location_at(app, endpoint, &sid).await,
                };
                let outcome = match location {
                    Ok(Some(dir)) => match directory_proofs.lookup(app, workspace, &dir).await {
                        Ok(Some(proof)) => ActiveOutcome::Owned(proof),
                        Ok(None) => ActiveOutcome::Foreign,
                        Err(()) => ActiveOutcome::Uncertain,
                    },
                    Ok(None) => ActiveOutcome::Foreign,
                    Err(err) if err.0 == Status::NOT_FOUND => ActiveOutcome::Foreign,
                    Err(_) => ActiveOutcome::LookupFailed,
                };
                (index, sid, outcome)
            }
        }))
        .buffer_unordered(8);
        let mut ws_closed_fut = Box::pin(ws_closed());
        loop {
            tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
                _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                _ = &mut ws_closed_fut => return Err(not_found()),
                step = tokio::time::timeout_at(page_deadline, checks.next()) => match step {
                    Ok(Some((index, sid, outcome))) => {
                        checked_count += 1;
                        checked[index] = true;
                        while checked.get(prefix) == Some(&true) {
                            prefix += 1;
                        }
                        if active_paginated
                            && !page_budget_armed
                            && ((total_ids >= ACTIVE_BATCH_MIN && matches!(&outcome, ActiveOutcome::Owned(_)))
                                || crate::worktrees::is_inventory_warm(&app, &workspace))
                        {
                            page_budget_armed = true;
                            page_deadline = filter_deadline.min(tokio::time::Instant::now() + deadlines.page_budget);
                        }
                        match outcome {
                            ActiveOutcome::Owned(proof) => {
                                owned_proofs.insert(sid, proof);
                            }
                            ActiveOutcome::Foreign => {
                                foreign_ids.push(sid);
                            }
                            ActiveOutcome::LookupFailed => {
                                failed_lookup_ids.push(sid);
                            }
                            ActiveOutcome::Uncertain => {
                                had_unresolved = true;
                            }
                        }
                        if active_paginated
                            && owned_proofs.len() >= ACTIVE_PAGE_LIMIT
                            && checked_count < total_ids
                        {
                            // A later row can be useful now, but the cursor must stop
                            // before any unchecked ID. Later pages can repeat that row.
                            cursor_sid = prefix.checked_sub(1).map(|index| ids[index].clone());
                            had_unresolved |= cursor_sid.is_none();
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(_) => {
                        if active_paginated && prefix > 0 {
                            cursor_sid = Some(ids[prefix - 1].clone());
                        } else {
                            had_unresolved = true;
                        }
                        break;
                    }
                },
            }
        }
    }

    // 2b. Recheck any session initially classified as foreign whose placement changed during the
    //     scan so a move INTO this workspace never produces a false-complete omission or advances
    //     a paginated cursor past an unresolved ID.
    let mut earliest_unresolved_foreign: Option<String> = None;
    let movement_deadline = if active_paginated {
        placement_deadline.min(tokio::time::Instant::now() + ACTIVE_MOVE_RECHECK_BUDGET)
    } else {
        placement_deadline
    };
    if !foreign_ids.is_empty() && app.session_placement_changed_since(foreign_rev, &foreign_ids) {
        for pass in 0..2 {
            let pass_rev = app.session_placement_snapshot();
            let changed = app.session_placement_changed_ids(foreign_rev, &foreign_ids);
            if changed.is_empty() {
                break;
            }
            foreign_rev = pass_rev;
            let mut unresolved_in_pass: Option<String> = None;
            {
                let mut rechecks = stream::iter(changed.iter().cloned().map(|sid| {
                    let app = &app;
                    let workspace = &workspace;
                    let endpoint = &endpoint;
                    let directory_proofs = &directory_proofs;
                    async move {
                        let outcome = match session_location_at(app, endpoint, &sid).await {
                            Ok(Some(dir)) => match directory_proofs.lookup(app, workspace, &dir).await {
                                Ok(Some(proof)) => ActiveOutcome::Owned(proof),
                                Ok(None) => ActiveOutcome::Foreign,
                                Err(()) => ActiveOutcome::Uncertain,
                            },
                            Ok(None) => ActiveOutcome::Foreign,
                            Err(err) if err.0 == Status::NOT_FOUND => ActiveOutcome::Foreign,
                            Err(_) => ActiveOutcome::LookupFailed,
                        };
                        (sid, outcome)
                    }
                }))
                .buffer_unordered(8);
                let mut resolved_ids: HashSet<String> = HashSet::with_capacity(changed.len());
                let mut ws_closed_fut = Box::pin(ws_closed());
                loop {
                    tokio::select! {
                        biased;
                        _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
                        _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                        _ = &mut ws_closed_fut => return Err(not_found()),
                        step = tokio::time::timeout_at(movement_deadline, rechecks.next()) => match step {
                            Ok(Some((sid, outcome))) => {
                                resolved_ids.insert(sid.clone());
                                match outcome {
                                    ActiveOutcome::Owned(proof) => {
                                        foreign_ids.retain(|f| f != &sid);
                                        owned_proofs.insert(sid, proof);
                                    }
                                    ActiveOutcome::Foreign => {}
                                    ActiveOutcome::LookupFailed | ActiveOutcome::Uncertain => {
                                        unresolved_in_pass = Some(match unresolved_in_pass {
                                            Some(prev) => prev.min(sid),
                                            None => sid,
                                        });
                                    }
                                }
                            }
                            Ok(None) => break,
                            Err(_) => {
                                for pending in &changed {
                                    if !resolved_ids.contains(pending) {
                                        unresolved_in_pass = Some(match unresolved_in_pass {
                                            Some(prev) => prev.min(pending.clone()),
                                            None => pending.clone(),
                                        });
                                    }
                                }
                                break;
                            }
                        },
                    }
                }
            }
            if let Some(sid) = unresolved_in_pass {
                if !active_paginated {
                    return Err(upstream_error());
                }
                had_unresolved = true;
                earliest_unresolved_foreign = Some(match earliest_unresolved_foreign {
                    Some(prev) => prev.min(sid),
                    None => sid,
                });
                break;
            }
            if foreign_ids.is_empty() || !app.session_placement_changed_since(foreign_rev, &foreign_ids) {
                break;
            }
            if pass == 1 {
                if !active_paginated {
                    return Err(upstream_error());
                }
                let still_changed = app.session_placement_changed_ids(foreign_rev, &foreign_ids);
                if let Some(min_sid) = still_changed.into_iter().min() {
                    had_unresolved = true;
                    earliest_unresolved_foreign = Some(match earliest_unresolved_foreign {
                        Some(prev) => prev.min(min_sid),
                        None => min_sid,
                    });
                }
            }
        }
    }
    if let (Some(unresolved), Some(cursor)) = (earliest_unresolved_foreign.as_deref(), cursor_sid.as_deref())
        && unresolved <= cursor
    {
        cursor_sid = None;
    }

    // 3. Establish whether any failed record lookup belonged to this workspace before marking
    //    the read incomplete (so a broken foreign session never causes 502s for healthy workspaces).
    if active_paginated {
        had_unresolved |= !failed_lookup_ids.is_empty();
    } else if !failed_lookup_ids.is_empty() && !had_unresolved {
        let lookup_result = tokio::select! {
            biased;
            _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
            _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
            _ = ws_closed() => return Err(not_found()),
            res = resolve_failed_active_lookups(&app, &workspace, &endpoint, &failed_lookup_ids, filter_deadline) => res,
        };
        match lookup_result {
            Ok(false) => {}
            Ok(true) | Err(()) => {
                had_unresolved = true;
            }
        }
    }

    active.retain(|sid, _| owned_proofs.contains_key(sid));
    principal.live()?;
    if !app.native.current(&endpoint) {
        return Err(upstream_error());
    }
    if !app.workspace(&id).is_ok_and(|current| current.id == workspace.id && current.path == workspace.path) {
        return Err(not_found());
    }

    // 4. Recheck current session placement within `placement_deadline`, preserving sessions that
    //    moved to another owned checkout of this workspace and repeating once if an affected
    //    session moved or was deleted mid-recheck. Provisionally omitted `MovedOrGone` IDs are
    //    tracked with their recheck pass revision in `omitted_after_recheck` so moving back into
    //    the workspace before publication cannot produce a false-complete omission.
    let mut final_placement_rev = app.session_placement_snapshot();
    let mut omitted_after_recheck: HashMap<String, u64> = HashMap::new();
    if !owned_proofs.is_empty() {
        enum PlacementRecheck {
            Same,
            MovedWithin(crate::worktrees::OwnedProof),
            MovedOrGone,
            Uncertain,
        }
        for pass in 0..2 {
            final_placement_rev = app.session_placement_snapshot();
            let pass_rev = final_placement_rev;
            let mut placement_targets: Vec<(String, String)> =
                owned_proofs.iter().map(|(sid, proof)| (sid.clone(), proof.directory().to_owned())).collect();
            placement_targets.sort_by(|a, b| a.0.cmp(&b.0));
            let target_sids: Vec<String> = placement_targets.iter().map(|(sid, _)| sid.clone()).collect();
            if active_paginated {
                let changed: HashSet<_> =
                    app.session_placement_changed_ids(scan_placement_rev, &target_sids).into_iter().collect();
                // Refresh known moves that can still contribute rows. The final point reads
                // verify stable candidates too, including moves whose SSE event is delayed.
                placement_targets.retain(|(sid, _)| changed.contains(sid));
            }
            let mut recheck_timed_out = false;
            {
                let mut rechecks = stream::iter(placement_targets.into_iter().map(|(sid, expected_dir)| {
                    let app = &app;
                    let workspace = &workspace;
                    let endpoint = &endpoint;
                    let directory_proofs = &directory_proofs;
                    async move {
                        let status = match session_location_at(app, endpoint, &sid).await {
                            Ok(Some(dir)) if dir == expected_dir => PlacementRecheck::Same,
                            Ok(Some(new_dir)) => match directory_proofs.lookup(app, workspace, &new_dir).await {
                                Ok(Some(proof)) => PlacementRecheck::MovedWithin(proof),
                                Ok(None) => PlacementRecheck::MovedOrGone,
                                Err(()) => PlacementRecheck::Uncertain,
                            },
                            Ok(None) => PlacementRecheck::MovedOrGone,
                            Err(err) if err.0 == Status::NOT_FOUND => PlacementRecheck::MovedOrGone,
                            Err(_) => PlacementRecheck::Uncertain,
                        };
                        (sid, status)
                    }
                }))
                .buffer_unordered(8);
                let mut ws_closed_fut = Box::pin(ws_closed());
                loop {
                    tokio::select! {
                        biased;
                        _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
                        _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                        _ = &mut ws_closed_fut => return Err(not_found()),
                        step = tokio::time::timeout_at(movement_deadline, rechecks.next()) => match step {
                            Ok(Some((_, PlacementRecheck::Same))) => {}
                            Ok(Some((sid, PlacementRecheck::MovedWithin(new_proof)))) => {
                                owned_proofs.insert(sid, new_proof);
                            }
                            Ok(Some((sid, PlacementRecheck::MovedOrGone))) => {
                                owned_proofs.remove(&sid);
                                active.remove(&sid);
                                omitted_after_recheck.insert(sid, pass_rev);
                            }
                            Ok(Some((sid, PlacementRecheck::Uncertain))) => {
                                owned_proofs.remove(&sid);
                                active.remove(&sid);
                                had_unresolved = true;
                            }
                            Ok(None) => break,
                            Err(_) => {
                                recheck_timed_out = true;
                                break;
                            }
                        },
                    }
                }
            }
            if recheck_timed_out {
                if !active_paginated {
                    return Err(upstream_error());
                }
                // The final point reads can still prove candidates from the first scan.
                had_unresolved = true;
                break;
            }
            // Paginated reads verify each surviving placement again before publication. Keep the
            // verified candidates and let that pass discard any IDs still moving.
            if active_paginated
                || owned_proofs.is_empty()
                || !app.session_placement_changed_since(final_placement_rev, &target_sids)
            {
                break;
            }
            if pass == 1 {
                return Err(upstream_error());
            }
        }
    }

    // 5. Final publication checkout & placement guard within `total_deadline` BEFORE selecting
    //    the HTTP status: arm live filesystem watchers and deletion fences off the async worker,
    //    verify all distinct proofs (including reverse confirmation), and confirm authoritative
    //    native placement for every surviving session so neither a checkout loss nor a move with
    //    a delayed/withheld SSE event can publish stale membership.
    let mut publication_guard: Option<ActiveCheckoutGuard> = None;
    if !owned_proofs.is_empty() {
        for pass in 0..2 {
            let mut entries: Vec<(String, crate::worktrees::OwnedProof)> =
                owned_proofs.iter().map(|(sid, proof)| (sid.clone(), proof.clone())).collect();
            entries.sort_by(|a, b| a.1.directory().cmp(b.1.directory()).then_with(|| a.0.cmp(&b.0)));
            let mut final_distinct: Vec<crate::worktrees::OwnedProof> = Vec::new();
            let mut final_sid_idx: HashMap<String, usize> = HashMap::with_capacity(entries.len());
            for (sid, proof) in entries {
                let idx =
                    final_distinct.iter().position(|existing| existing.same_authority(&proof)).unwrap_or_else(|| {
                        final_distinct.push(proof);
                        final_distinct.len() - 1
                    });
                final_sid_idx.insert(sid, idx);
            }
            let arm_proofs = final_distinct.clone();
            let guard = tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
                _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                _ = ws_closed() => return Err(not_found()),
                res = tokio::time::timeout_at(
                    total_deadline,
                    tokio::task::spawn_blocking(move || ActiveCheckoutGuard::arm(&arm_proofs)),
                ) => res
                    .map_err(|_| upstream_error())?
                    .map_err(|_| upstream_error())?
                    .map_err(|_| upstream_error())?,
            };
            let app_final = app.clone();
            let guard_revoked_check = Arc::clone(&guard.revoked);
            let hook_ws_id = workspace.id;
            let final_live: Vec<bool> = tokio::select! {
                biased;
                _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
                _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                _ = ws_closed() => return Err(not_found()),
                res = tokio::time::timeout_at(
                    total_deadline,
                    tokio::task::spawn_blocking(move || {
                        let mut live: Vec<bool> = final_distinct
                            .iter()
                            .map(|proof| {
                                run_proof_hook(hook_ws_id, proof.directory());
                                proof.live(&app_final)
                            })
                            .collect();
                        let surviving = live.iter().filter(|&&ok| ok).count();
                        if surviving > 1 || guard_revoked_check.load(Ordering::Acquire) {
                            for idx in (0..final_distinct.len()).rev() {
                                if live[idx] && !final_distinct[idx].live(&app_final) {
                                    live[idx] = false;
                                }
                            }
                        }
                        live
                    }),
                ) => res.map_err(|_| upstream_error())?.map_err(|_| upstream_error())?,
            };
            active.retain(|sid, _| {
                let live = final_sid_idx.get(sid).and_then(|&idx| final_live.get(idx)).copied().unwrap_or(false);
                if !live {
                    owned_proofs.remove(sid);
                    had_unresolved = true;
                }
                live
            });
            let mut surviving_targets: Vec<(String, String)> =
                owned_proofs.iter().map(|(sid, proof)| (sid.clone(), proof.directory().to_owned())).collect();
            surviving_targets.sort_by(|a, b| a.0.cmp(&b.0));
            let surviving_sids: Vec<String> = surviving_targets.iter().map(|(sid, _)| sid.clone()).collect();
            if !active_paginated && app.session_placement_changed_since(final_placement_rev, &surviving_sids) {
                return Err(upstream_error());
            }
            if guard.fences_tripped() {
                return Err(upstream_error());
            }
            if owned_proofs.is_empty() {
                break;
            }
            if !guard.was_revoked() {
                // Confirm placement behind the filesystem guard. Check each positive result
                // again in reverse order to catch moves whose SSE notification has not arrived.
                // In-flight brokered mutations and move events also revoke placement evidence.
                if active_paginated {
                    final_placement_rev = app.session_placement_snapshot();
                }
                let mut confirmed = tokio::select! {
                    biased;
                    _ = principal.0.cancelled() => return Err(crate::auth::unauthorized()),
                    _ = app.native.wait_retired(&endpoint) => return Err(upstream_error()),
                    _ = ws_closed() => return Err(not_found()),
                    confirmed = async {
                        let confirmation_deadline = if active_paginated {
                            total_deadline.min(tokio::time::Instant::now() + ACTIVE_FINAL_PROOF_RESERVE)
                        } else {
                            total_deadline
                        };
                        let forward_deadline = if active_paginated && surviving_targets.len() > 1 {
                            let now = tokio::time::Instant::now();
                            // Leave time to reverse-confirm the good rows even if a point read hangs.
                            now + confirmation_deadline.saturating_duration_since(now) / 2
                        } else {
                            confirmation_deadline
                        };
                        let forward = confirm_placement_batch(
                            &app, &endpoint, active_paginated, forward_deadline, surviving_targets.clone(),
                        ).await;
                        if surviving_targets.len() <= 1 {
                            return forward;
                        }
                        let reverse =
                            surviving_targets.into_iter().rev().filter(|(sid, _)| forward.contains(sid)).collect();
                        confirm_placement_batch(&app, &endpoint, active_paginated, confirmation_deadline, reverse).await
                    } => confirmed,
                };
                if guard.is_tripped() {
                    if active_paginated && pass == 0 && !guard.fences_tripped() {
                        // A checkout changed during point verification. Re-arm and
                        // revalidate every surviving proof before serving any rows.
                        continue;
                    }
                    return Err(upstream_error());
                }
                for sid in app.session_placement_changed_ids(final_placement_rev, &surviving_sids) {
                    confirmed.remove(&sid);
                }
                if confirmed.len() < surviving_sids.len() {
                    if !active_paginated {
                        return Err(upstream_error());
                    }
                    had_unresolved = true;
                    active.retain(|sid, _| confirmed.contains(sid));
                    owned_proofs.retain(|sid, _| confirmed.contains(sid));
                }
                if !owned_proofs.is_empty() {
                    publication_guard = Some(guard);
                }
                break;
            }
            if !active_paginated || pass == 1 {
                return Err(upstream_error());
            }
        }
    }

    principal.live()?;
    if !app.native.current(&endpoint) {
        return Err(upstream_error());
    }
    if !app.workspace(&id).is_ok_and(|current| current.id == workspace.id && current.path == workspace.path) {
        return Err(not_found());
    }
    let mut published_sids: Vec<String> = owned_proofs.keys().cloned().collect();
    for sid in app.session_placement_changed_ids(final_placement_rev, &published_sids) {
        if !active_paginated {
            return Err(upstream_error());
        }
        had_unresolved = true;
        owned_proofs.remove(&sid);
        active.remove(&sid);
    }
    published_sids.retain(|sid| owned_proofs.contains_key(sid));
    if published_sids.is_empty() {
        publication_guard = None;
        if app.session_placement_changed_since(final_placement_rev, &[]) {
            had_unresolved = true;
        }
    }
    if let Some((ref after_sid, prefix_rev)) = prefix_cursor_guard
        && app.session_placement_changed_at_or_before(prefix_rev, after_sid)
    {
        had_unresolved = true;
    }
    if !foreign_ids.is_empty() && app.session_placement_changed_since(foreign_rev, &foreign_ids) {
        if !active_paginated {
            return Err(upstream_error());
        }
        let changed = app.session_placement_changed_ids(foreign_rev, &foreign_ids);
        if let Some(min_sid) = changed.into_iter().min() {
            had_unresolved = true;
            if cursor_sid.as_deref().is_some_and(|cursor| min_sid.as_str() <= cursor) {
                cursor_sid = None;
            }
        }
    }
    if !omitted_after_recheck.is_empty() {
        let mut min_changed_omitted: Option<String> = None;
        for (sid, omitted_rev) in &omitted_after_recheck {
            if app.session_placement_changed_since(*omitted_rev, std::slice::from_ref(sid)) {
                if !active_paginated {
                    return Err(upstream_error());
                }
                min_changed_omitted = Some(match min_changed_omitted {
                    Some(prev) => prev.min(sid.clone()),
                    None => sid.clone(),
                });
            }
        }
        if let Some(min_sid) = min_changed_omitted {
            had_unresolved = true;
            if cursor_sid.as_deref().is_some_and(|cursor| min_sid.as_str() <= cursor) {
                cursor_sid = None;
            }
        }
    }
    if owned_proofs.values().any(|proof| proof.authority().is_some_and(|authority| !authority.current(&app))) {
        return Err(upstream_error());
    }
    if publication_guard.as_ref().is_some_and(ActiveCheckoutGuard::is_tripped) {
        return Err(upstream_error());
    }

    // Non-paginated callers (Solid UI / blank-session cleanup) require a complete map or an error.
    if !active_paginated && (had_unresolved || cursor_sid.is_some()) {
        return Err(upstream_error());
    }
    if active_paginated {
        native["paginated"] = json!(true);
    }
    if had_unresolved {
        native["incomplete"] = json!(true);
    }
    if let Some(sid) = cursor_sid {
        let cursor_prefix_rev =
            prefix_cursor_guard.as_ref().map_or(scan_placement_rev, |(_, r)| (*r).min(scan_placement_rev));
        native["nextCursor"] = json!(app.issue_active_cursor(workspace.id, sid, cursor_prefix_rev));
    }

    let mut linked_authorities = Vec::new();
    let mut final_proofs: Vec<crate::worktrees::OwnedProof> = Vec::new();
    let mut final_placements: Vec<(String, String)> = Vec::with_capacity(owned_proofs.len());
    for (sid, proof) in &owned_proofs {
        if let Some(authority) = proof.authority()
            && !linked_authorities.contains(&authority)
        {
            linked_authorities.push(authority);
        }
        if !final_proofs.iter().any(|existing| existing.same_authority(proof)) {
            final_proofs.push(proof.clone());
        }
        final_placements.push((sid.clone(), proof.directory().to_owned()));
    }

    let payload = Bytes::from(serde_json::to_vec(&native).map_err(|_| upstream_error())?);
    let content_length = axum::http::HeaderValue::from(payload.len());
    let fence_empty_snapshot = !active_paginated || !had_unresolved;

    let guard_revoked = publication_guard.as_ref().map(|g| Arc::clone(&g.revoked));
    let guard_fences = publication_guard.as_ref().map(|g| g.fences.clone()).unwrap_or_default();

    // All budgeted validation finished before selecting HTTP 200; the body stream performs only
    // non-budgeted revocation checks while `CancelWrite` guards stalled writes.
    let body = {
        let body_app = app.clone();
        let body_id = id.clone();
        let body_ws_id = workspace.id;
        let body_ws_path = workspace.path.clone();
        let body_endpoint = endpoint.clone();
        let body_principal = principal.clone();
        let body_authorities = linked_authorities.clone();
        let body_sids = published_sids.clone();
        let body_revoked = guard_revoked.clone();
        let body_fences = guard_fences.clone();
        Body::from_stream(async_stream::stream! {
            let revoked_fast = body_principal.live().is_err()
                || !body_app.native.current(&body_endpoint)
                || !body_app
                    .workspace(&body_id)
                    .is_ok_and(|current| current.id == body_ws_id && current.path == body_ws_path)
                || body_revoked.as_ref().is_some_and(|flag| flag.load(Ordering::Acquire))
                || body_fences.iter().any(|f| !f.load(Ordering::Acquire))
                || body_authorities.iter().any(|authority| !authority.current(&body_app))
                || ((fence_empty_snapshot || !body_sids.is_empty())
                    && body_app.session_placement_changed_since(final_placement_rev, &body_sids));
            if revoked_fast {
                yield Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionAborted,
                    "active session publication guard revoked",
                ));
                return;
            }
            yield Ok::<_, std::io::Error>(payload);
        })
    };

    let base_abort =
        crate::shared::stream_abort(app.clone(), id.clone(), workspace.clone(), endpoint.clone(), principal.0.clone());
    let write_abort: crate::shared::AbortFuture = if final_proofs.is_empty() {
        base_abort
    } else {
        let abort_app = app.clone();
        let abort_endpoint = endpoint.clone();
        let abort_sids = published_sids;
        let abort_guard = publication_guard;
        Box::pin(async move {
            let checkout_revoked = async {
                let Some(ref guard) = abort_guard else {
                    std::future::pending::<()>().await;
                    return;
                };
                loop {
                    let notified = guard.notify.notified();
                    if guard.is_tripped() {
                        return;
                    }
                    notified.await;
                }
            };
            let authority_revoked = async {
                if linked_authorities.is_empty() {
                    std::future::pending::<()>().await;
                }
                loop {
                    let notified = abort_app.linked_authority_changed.notified();
                    if linked_authorities.iter().any(|authority| !authority.current(&abort_app)) {
                        return;
                    }
                    notified.await;
                }
            };
            let placement_event_revoked = async {
                loop {
                    let notified = abort_app.session_placement_changed.notified();
                    if abort_app.session_placement_changed_since(final_placement_rev, &abort_sids) {
                        return;
                    }
                    notified.await;
                }
            };
            let proof_and_placement_watch = async {
                const STALLED_RECHECK_INTERVAL: Duration = Duration::from_millis(50);
                loop {
                    // The initial body is freshly verified. Only a write still alive
                    // after this interval needs another round of native point reads.
                    tokio::time::sleep(STALLED_RECHECK_INTERVAL).await;
                    let proofs_check = final_proofs.clone();
                    let app_check = abort_app.clone();
                    let all_live =
                        tokio::task::spawn_blocking(move || proofs_check.iter().all(|proof| proof.live(&app_check)))
                            .await
                            .unwrap_or(false);
                    if !all_live {
                        return;
                    }
                    let check_futs: Vec<_> = final_placements
                        .iter()
                        .map(|(sid, expected_dir)| {
                            let app = abort_app.clone();
                            let endpoint = abort_endpoint.clone();
                            let sid = sid.clone();
                            let expected_dir = expected_dir.clone();
                            async move {
                                matches!(
                                    session_location_at(&app, &endpoint, &sid).await,
                                    Ok(Some(ref dir)) if dir == &expected_dir
                                )
                            }
                        })
                        .collect();
                    let mut checks = stream::iter(check_futs).buffered(8);
                    while let Some(ok) = checks.next().await {
                        if !ok {
                            return;
                        }
                    }
                }
            };
            tokio::select! {
                _ = base_abort => {}
                _ = checkout_revoked => {}
                _ = authority_revoked => {}
                _ = placement_event_revoked => {}
                _ = proof_and_placement_watch => {}
            }
        })
    };

    let mut out = (
        [
            (header::CONTENT_TYPE, axum::http::HeaderValue::from_static("application/json")),
            (header::CONTENT_LENGTH, content_length),
        ],
        body,
    )
        .into_response();
    out.extensions_mut().insert(crate::shared::CancelWrite::new(write_abort));
    Ok(out)
}
