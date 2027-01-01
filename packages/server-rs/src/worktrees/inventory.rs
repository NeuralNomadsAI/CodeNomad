//! The checkout inventory: `git worktree list` joined to native projects, cached for event routing.
mod cache;
pub(crate) mod config;
mod discovery;
pub(super) mod layout;
mod root;
mod scan;
mod timing;
mod tree;
mod verify;

use super::linked::{conflict, native_error};
use crate::{App, Error, Workspace};
pub use cache::{
    EventCache, blocking_invalidation, event_catalogue_at, forget, invalidate, invalidate_blocking, invalidate_project,
};
pub(crate) use cache::{
    HttpSnapshot, ReadMode, emit_git_changed, emit_git_init_changed, emit_worktrees_changed, http_read,
    http_read_with_local, is_http_inventory_warm, warm_http_snapshot,
};
pub(super) use cache::{
    LastKnownLookup, ReadProof, authority_revision, event_revision, git_unusable, history_catalogue, http_list,
    last_known_catalogue, media_http_read, receipt_catalogue, revision, trigger_background_sse_refresh,
    workspace_revision,
};
pub(super) use config::config_keeps_worktree;
use discovery::{catalogue_in_at_shared, catalogue_in_at_timed};
use futures_util::future::BoxFuture;
pub use layout::readable_checkout;
pub(super) use layout::{CONFIG_CHANGED_ERROR, inventory_read, physical_checkout};
pub(crate) use layout::{Physical, RootCheckout, probe_root_checkout};
use layout::{precheck_root, probe_root_checkout_with_pre};
use root::start_prefetched_location;
pub(crate) use root::{ScopeRoot, list_registered_directories, root_supported_with, scope_root};
pub(super) use scan::default_owner;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};
use std::time::Duration;
use timing::{Phase, ScanPhases};
pub use tree::{Catalogue, Tree, scope};
pub(super) use verify::checkout_slug;

const REFRESH_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) const SCAN_TIMEOUT: Duration = REFRESH_TIMEOUT;
const ROOT_REGISTRATION_MISSING: &str = "worktree_root_registration_missing";

#[derive(Clone, Copy, PartialEq, Eq)]
enum CatalogueRead {
    Refresh,
    Listed,
    Registered,
}

impl CatalogueRead {
    fn discovery(refresh: bool) -> Self {
        if refresh { Self::Refresh } else { Self::Listed }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Refresh => "refresh",
            Self::Listed => "listed",
            Self::Registered => "registered",
        }
    }
}

#[derive(Clone)]
pub(super) struct ScanContext {
    scope: PathBuf,
    native: Arc<dyn crate::opencode_wire::NativeConnection>,
    workspace_valid: Option<Arc<dyn Fn(uuid::Uuid) -> bool + Send + Sync>>,
    cache: cache::EventCache,
    list_gate: Arc<tokio::sync::Mutex<()>>,
    refresh_flight: Option<cache::RefreshFlight>,
    repo_flight: Option<cache::RepoFlightRef>,
    observed_epoch: Arc<AtomicU64>,
    blocking_reset_snapshot: Arc<AtomicU64>,
    http_start_epoch: Option<u64>,
}

impl ScanContext {
    pub(super) fn from_app(app: &App, workspace_id: uuid::Uuid) -> Self {
        let workspaces = Arc::clone(&app.inner);
        let workspace_valid: Arc<dyn Fn(uuid::Uuid) -> bool + Send + Sync> =
            Arc::new(move |id: uuid::Uuid| workspaces.lock().unwrap().workspaces.iter().any(|item| item.id == id));
        Self {
            scope: app.scope.clone(),
            native: app.native_connection(),
            workspace_valid: Some(workspace_valid),
            cache: Arc::clone(&app.linked_events),
            list_gate: cache::native_list_gate(app, workspace_id),
            refresh_flight: None,
            repo_flight: None,
            observed_epoch: Arc::new(AtomicU64::new(0)),
            blocking_reset_snapshot: Arc::new(AtomicU64::new(0)),
            http_start_epoch: None,
        }
    }

    fn with_refresh_flight(mut self, flight: cache::RefreshFlight) -> Self {
        self.refresh_flight = Some(flight);
        self
    }

    fn with_repo_flight(mut self, flight: cache::RepoFlightRef) -> Self {
        self.repo_flight = Some(flight);
        self
    }

    pub(super) fn with_http_start_epoch(mut self, epoch: u64) -> Self {
        self.http_start_epoch = Some(epoch);
        self
    }

    pub(super) fn is_fenced_by_blocking_reset(&self, cache: &cache::InventoryCache) -> bool {
        self.http_start_epoch.is_some_and(|start| start < cache.blocking_reset())
    }

    fn blocking_reset_snapshot(&self) -> u64 {
        self.blocking_reset_snapshot.load(Ordering::Relaxed)
    }

    fn set_blocking_reset_snapshot(&self, epoch: u64) {
        self.blocking_reset_snapshot.store(epoch, Ordering::Relaxed);
    }

    fn observed_epoch(&self) -> u64 {
        self.observed_epoch.load(Ordering::Relaxed)
    }

    pub(super) fn native(&self) -> &dyn crate::opencode_wire::NativeConnection {
        self.native.as_ref()
    }

    fn workspace_valid(&self, id: uuid::Uuid) -> bool {
        self.workspace_valid.as_ref().is_none_or(|check| check(id))
    }
}

struct PrecheckedScan {
    local: Physical,
    main: Option<Physical>,
    config: Option<config::EffectiveConfig>,
}

impl PrecheckedScan {
    fn local_only(local: Physical) -> Self {
        Self { local, main: None, config: None }
    }

    fn from_proof(proof: &cache::CachedRootProof) -> Self {
        Self { local: (*proof.local).clone(), main: Some((*proof.main).clone()), config: Some((*proof.config).clone()) }
    }
}

pub(super) enum PrefetchedLocation {
    InFlight(BoxFuture<'static, Result<(Value, Duration), Error>>),
    Done(Result<(Value, Duration), Error>),
}

#[cfg(test)]
pub(in crate::worktrees) fn root_verifier_uses_filesystem(config: &str) -> bool {
    matches!(config::root_verifier_from_entries(config), scan::RootVerifier::Filesystem)
}
pub async fn catalogue(app: &App, w: &Workspace, refresh: bool) -> Result<Catalogue, Error> {
    catalogue_with_endpoint(app, w, refresh).await.map(|(catalogue, _)| catalogue)
}

pub(super) async fn catalogue_with_endpoint(
    app: &App,
    w: &Workspace,
    refresh: bool,
) -> Result<(Catalogue, Arc<crate::opencode_wire::Endpoint>), Error> {
    let read = CatalogueRead::discovery(refresh);
    let ctx = ScanContext::from_app(app, w.id);
    let mut phases = ScanPhases::new("catalogue", read.label(), w.id);
    let result = crate::git_exec::with_timing(phases.git.clone(), async {
        let deadline = tokio::time::Instant::now() + SCAN_TIMEOUT;
        phases.enter(Phase::Acquire);
        let endpoint = ctx.native.acquire(deadline).await.map_err(|_| native_error())?;
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            phases.timed_out = true;
            return Err(native_error());
        }
        let cat = catalogue_in_at_timed(&ctx, w, read, true, Some(&endpoint), remaining, None, &mut phases).await?;
        Ok((cat, endpoint))
    })
    .await;
    phases.finish(if result.is_ok() {
        "ok"
    } else if phases.timed_out {
        "timeout"
    } else {
        "err"
    });
    result
}

pub(crate) async fn catalogue_at(
    app: &App,
    w: &Workspace,
    refresh: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: std::time::Duration,
) -> Result<Catalogue, Error> {
    scan_at(ScanContext::from_app(app, w.id), w, CatalogueRead::discovery(refresh), endpoint, timeout).await
}

/// Private readback for an already dispatched mutation. Closing the tab ends admission,
/// but settlement still needs the original endpoint, project and physical workspace.
pub(super) async fn settlement_catalogue(
    app: &App,
    w: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    before: &Catalogue,
) -> Result<Catalogue, Error> {
    let mut ctx = ScanContext::from_app(app, w.id);
    ctx.workspace_valid = None;
    let current = scan_at(ctx, w, CatalogueRead::Listed, Some(endpoint), SCAN_TIMEOUT).await?;
    if !app.native.current(endpoint)
        || current.project != before.project
        || current.main != before.main
        || !current.get("root")?.same_destination(before.get("root")?)
    {
        return Err(conflict("Workspace changed"));
    }
    Ok(current)
}

async fn scan_at(
    ctx: ScanContext,
    w: &Workspace,
    read: CatalogueRead,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: Duration,
) -> Result<Catalogue, Error> {
    let mut phases = ScanPhases::new("catalogue-at", read.label(), w.id);
    let result = crate::git_exec::with_timing(
        phases.git.clone(),
        catalogue_in_at_timed(&ctx, w, read, true, endpoint, timeout, None, &mut phases),
    )
    .await;
    phases.finish(if result.is_ok() {
        "ok"
    } else if phases.timed_out {
        "timeout"
    } else {
        "err"
    });
    result
}

#[cfg(test)]
async fn catalogue_in_at(
    app: &App,
    w: &Workspace,
    read: CatalogueRead,
    scoped: bool,
    endpoint: Option<&Arc<crate::opencode_wire::Endpoint>>,
    timeout: std::time::Duration,
    prechecked_local: Option<Physical>,
) -> Result<Catalogue, Error> {
    let ctx = ScanContext::from_app(app, w.id);
    let mut phases = ScanPhases::new("test", read.label(), w.id);
    catalogue_in_at_timed(&ctx, w, read, scoped, endpoint, timeout, prechecked_local, &mut phases).await
}

fn remaining_budget(deadline: tokio::time::Instant) -> Result<Duration, Error> {
    let left = deadline.saturating_duration_since(tokio::time::Instant::now());
    if left.is_zero() { Err(native_error()) } else { Ok(left) }
}
