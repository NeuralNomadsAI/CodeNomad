//! Directory proof resolution and event ownership checks for session media and transcripts.
use super::super::git_discovery::{shares_common_directory, shares_common_directory_strict};
use super::super::{DirectoryAuthority, DirectoryProof, ProofMode, catalogue_proof};
use super::read_fast::{FastMedia, try_fast_media_directory};
use crate::worktrees::{inventory, linked::native_error};
use crate::{App, Workspace, fs_util::paths};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub(super) type Permit = Arc<tokio::sync::OwnedSemaphorePermit>;

pub(super) struct MediaRequest<'a> {
    pub(super) app: &'a App,
    pub(super) workspace: &'a Workspace,
    pub(super) endpoint: &'a Arc<crate::opencode_wire::Endpoint>,
    pub(super) path: &'a Path,
    pub(super) external: bool,
}

impl MediaRequest<'_> {
    pub(super) fn is_current(&self) -> bool {
        self.app.native.current(self.endpoint) && self.app.workspace(&self.workspace.id.to_string()).is_ok()
    }
}

enum RootOnlyOutcome {
    Continue,
    Resolved(Option<DirectoryProof>),
}

enum AttemptOutcome {
    Retry,
    Resolved(Option<DirectoryProof>),
}

enum ValidatedOutcome {
    Resolved(Option<DirectoryProof>),
    RetryAttempt,
    Refresh(inventory::ReadMode),
}

async fn catalogue_proof_live_async(
    catalogue: Arc<inventory::Catalogue>,
    path: PathBuf,
    external: bool,
    scope: Option<PathBuf>,
    slot: Option<Permit>,
) -> Option<DirectoryProof> {
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        catalogue_proof(&catalogue, &path, external, ProofMode::Media).filter(|proof| {
            scope
                .as_ref()
                .is_none_or(|scope| proof.tree.as_ref().is_none_or(|tree| tree.registered().starts_with(scope)))
                && proof.live(&path)
        })
    })
    .await
    .ok()?
}

pub(crate) async fn catalogue_owns_event(catalogue: Arc<inventory::Catalogue>, path: PathBuf, external: bool) -> bool {
    catalogue_proof_live_async(catalogue, path, external, None, None).await.is_some()
}

/// Checks `catalogue.root_live_for(&opened)` and event ownership in one blocking worker pass.
/// Returns `None` if the cached root checkout layout is no longer live so the caller falls back
/// to `root_only(w)`.
pub(crate) async fn catalogue_owns_event_if_root_live(
    catalogue: Arc<inventory::Catalogue>,
    opened: PathBuf,
    path: PathBuf,
    external: bool,
) -> Option<bool> {
    tokio::task::spawn_blocking(move || {
        if !catalogue.root_live_for(&opened) {
            return None;
        }
        let owned =
            catalogue_proof(&catalogue, &path, external, ProofMode::Media).is_some_and(|proof| proof.live(&path));
        Some(owned)
    })
    .await
    .ok()
    .flatten()
}

pub(super) async fn canonical_root_proof(root: &Path, external: bool, slot: Option<Permit>) -> Option<DirectoryProof> {
    let root_path = root.to_path_buf();
    let root_id = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        (paths::canonicalize(&root_path).ok().as_ref() == Some(&root_path))
            .then(|| crate::fs_util::directory_identity(&root_path).ok())
            .flatten()
    })
    .await
    .ok()
    .flatten()?;
    Some(DirectoryProof {
        tree: None,
        source: None,
        root: Some((root.to_path_buf(), root_id)),
        external,
        media: true,
        authority: None,
    })
}

async fn try_root_only_media_proof(
    req: &MediaRequest<'_>,
    strict_media: bool,
    slot: Option<Permit>,
) -> Result<RootOnlyOutcome, crate::Error> {
    let Some(subfolders) = crate::worktrees::root_only_with_slot(req.workspace, slot.clone()).await? else {
        return Ok(RootOnlyOutcome::Continue);
    };
    if !req.is_current() {
        return Err(native_error());
    }
    if !subfolders {
        return if strict_media { Err(native_error()) } else { Ok(RootOnlyOutcome::Resolved(None)) };
    }
    if strict_media {
        crate::worktrees::strict_non_git_workspace(req.workspace).await?;
    }
    Ok(RootOnlyOutcome::Resolved(canonical_root_proof(&req.workspace.path, req.external, slot).await))
}

async fn verify_external_common_directory(
    req: &MediaRequest<'_>,
    anchor: &Path,
    strict_media: bool,
) -> Result<bool, crate::Error> {
    let shared = if strict_media {
        shares_common_directory_strict(&req.workspace.path, anchor).await
    } else {
        shares_common_directory(&req.workspace.path, anchor).await
    }
    .map_err(|_| native_error())?;
    if !shared && !req.is_current() {
        return Err(native_error());
    }
    Ok(shared)
}

async fn resolve_strict_media_directory(
    req: &MediaRequest<'_>,
    slot: Option<Permit>,
) -> Result<Option<DirectoryProof>, crate::Error> {
    // TS `session-media` forces `location -> refresh -> list` under the 30 s media budget.
    let timeout = std::time::Duration::from_secs(30);
    for _ in 0..4 {
        let revision = inventory::workspace_revision(req.app, req.workspace.id);
        let catalogue = inventory::catalogue_at(req.app, req.workspace, true, Some(req.endpoint), timeout).await?;
        if !req.is_current() {
            return Err(native_error());
        }
        let proof =
            catalogue_proof_live_async(Arc::new(catalogue), req.path.to_path_buf(), req.external, None, slot.clone())
                .await;
        if !req.is_current() {
            return Err(native_error());
        }
        if inventory::workspace_revision(req.app, req.workspace.id) != revision {
            continue;
        }
        return Ok(proof);
    }
    Err(native_error())
}

pub(super) fn bind_authority(authority: DirectoryAuthority, proof: Option<DirectoryProof>) -> Option<DirectoryProof> {
    proof.map(|mut p| {
        p.authority = Some(authority);
        p
    })
}

async fn try_validated_media_attempt(
    req: &MediaRequest<'_>,
    authority: DirectoryAuthority,
    slot: Option<Permit>,
) -> Result<ValidatedOutcome, crate::Error> {
    let hit = inventory::media_http_read(req.app, req.workspace, req.endpoint, inventory::ReadMode::Validated).await?;
    if !req.is_current() {
        return Err(native_error());
    }
    let Some(catalogue) = hit.snapshot.catalogue() else {
        return Ok(ValidatedOutcome::Resolved(None));
    };
    let root_live = if hit.from_cache {
        let cat = Arc::clone(&catalogue);
        let opened = req.workspace.path.clone();
        tokio::task::spawn_blocking(move || cat.root_live_for(&opened)).await.unwrap_or(false)
    } else {
        true
    };
    if !req.is_current() {
        return Err(native_error());
    }
    if !root_live {
        return Ok(ValidatedOutcome::Refresh(inventory::ReadMode::Fresh));
    }
    let cat_check = Arc::clone(&catalogue);
    let proof = catalogue_proof_live_async(catalogue, req.path.to_path_buf(), req.external, None, slot).await;
    if !req.is_current() {
        return Err(native_error());
    }
    if !authority.current(req.app) {
        return Ok(ValidatedOutcome::RetryAttempt);
    }
    let admin_changed = if proof.is_none() && hit.from_cache && hit.refreshed_on_miss {
        tokio::task::spawn_blocking(move || cat_check.worktrees_admin_changed()).await.unwrap_or(false)
    } else {
        false
    };
    if proof.is_some() || !hit.from_cache || (hit.refreshed_on_miss && !admin_changed) {
        return Ok(ValidatedOutcome::Resolved(bind_authority(authority, proof)));
    }
    Ok(ValidatedOutcome::Refresh(inventory::ReadMode::RefreshOnMiss(hit.generation)))
}

async fn resolve_transcript_media_attempt(
    req: &MediaRequest<'_>,
    slot: Option<Permit>,
) -> Result<AttemptOutcome, crate::Error> {
    let authority = DirectoryAuthority::capture(req.app, req.workspace);
    let registered =
        inventory::media_http_read(req.app, req.workspace, req.endpoint, inventory::ReadMode::Registered).await?;
    let Some(catalogue) = registered.snapshot.catalogue() else {
        return Ok(AttemptOutcome::Resolved(None));
    };
    let proof = catalogue_proof_live_async(catalogue, req.path.to_path_buf(), req.external, None, slot.clone()).await;
    if !req.is_current() {
        return Err(native_error());
    }
    if !authority.current(req.app) {
        return Ok(AttemptOutcome::Retry);
    }
    if proof.is_some() || !registered.registered_only {
        return Ok(AttemptOutcome::Resolved(bind_authority(authority, proof)));
    }
    let retry_mode = match try_validated_media_attempt(req, authority, slot.clone()).await? {
        ValidatedOutcome::Resolved(proof) => return Ok(AttemptOutcome::Resolved(proof)),
        ValidatedOutcome::RetryAttempt => return Ok(AttemptOutcome::Retry),
        ValidatedOutcome::Refresh(mode) => mode,
    };
    let refreshed = inventory::media_http_read(req.app, req.workspace, req.endpoint, retry_mode).await?;
    if !req.is_current() {
        return Err(native_error());
    }
    let Some(catalogue) = refreshed.snapshot.catalogue() else {
        return Ok(AttemptOutcome::Resolved(None));
    };
    let proof = catalogue_proof_live_async(catalogue, req.path.to_path_buf(), req.external, None, slot).await;
    if !req.is_current() {
        return Err(native_error());
    }
    if !authority.current(req.app) {
        return Ok(AttemptOutcome::Retry);
    }
    Ok(AttemptOutcome::Resolved(bind_authority(authority, proof)))
}

async fn resolve_transcript_media_directory(
    req: &MediaRequest<'_>,
    slot: Option<Permit>,
) -> Result<Option<DirectoryProof>, crate::Error> {
    // Transcript reads can use the registered inventory. Discovery is needed
    // only if the physical target cannot be proved from those registrations.
    for _ in 0..4 {
        match resolve_transcript_media_attempt(req, slot.clone()).await? {
            AttemptOutcome::Retry => continue,
            AttemptOutcome::Resolved(proof) => return Ok(proof),
        }
    }
    Err(native_error())
}

pub(crate) async fn media_directory(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    path: &Path,
    anchor: &Path,
    strict_media: bool,
) -> Result<Option<DirectoryProof>, crate::Error> {
    media_directory_with_slot(app, workspace, endpoint, path, anchor, strict_media, None).await
}

pub(crate) async fn media_directory_with_slot(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    path: &Path,
    anchor: &Path,
    strict_media: bool,
    slot: Option<Permit>,
) -> Result<Option<DirectoryProof>, crate::Error> {
    resolve_media_directory(app, workspace, endpoint, path, anchor, strict_media, slot, !strict_media).await
}

/// A conversation read answers from disk. The inventory proof it used to await runs after it,
/// with the same native calls, unless a snapshot is still fresh. One per workspace at a time,
/// and none for a retry delay after a failure.
pub(crate) fn refresh_after_read(
    app: &crate::Shared,
    workspace: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    directory: &str,
) {
    if inventory::warm_http_snapshot(app, workspace).is_some() {
        return;
    }
    let Some(claim) = inventory::ReadProof::claim(app, workspace.id) else {
        return;
    };
    let (app, workspace) = (app.clone(), workspace.clone());
    let (endpoint, directory) = (endpoint.clone(), directory.to_owned());
    tokio::spawn(crate::diagnostics::suppress(async move {
        let (scope, root) = (app.scope.clone(), workspace.path.clone());
        let resolved =
            tokio::task::spawn_blocking(move || super::resolve_media_path(&scope, Some(&root), &directory)).await;
        let proved = match resolved {
            Ok(Some((path, anchor))) => {
                Box::pin(awaited_media_directory(&app, &workspace, &endpoint, &path, &anchor)).await.is_ok()
            }
            Ok(None) => true,
            Err(_) => false,
        };
        if proved {
            claim.succeeded();
        }
    }));
}

/// The non-strict proof that awaits the inventory: destructive operations and the refresh after
/// a read, never the reads' last-known lookup.
pub(crate) async fn awaited_media_directory(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    path: &Path,
    anchor: &Path,
) -> Result<Option<DirectoryProof>, crate::Error> {
    resolve_media_directory(app, workspace, endpoint, path, anchor, false, None, false).await
}

#[allow(clippy::too_many_arguments)]
async fn resolve_media_directory(
    app: &App,
    workspace: &Workspace,
    endpoint: &Arc<crate::opencode_wire::Endpoint>,
    path: &Path,
    anchor: &Path,
    strict_media: bool,
    slot: Option<Permit>,
    read: bool,
) -> Result<Option<DirectoryProof>, crate::Error> {
    let req = MediaRequest { app, workspace, endpoint, path, external: !path.starts_with(&workspace.path) };
    if !req.is_current() {
        return Err(native_error());
    }
    if !path.starts_with(&app.scope) {
        return Ok(None);
    }
    if path == workspace.path {
        return Ok(canonical_root_proof(&workspace.path, req.external, slot).await);
    }
    if read {
        if let FastMedia::Resolved(proof) = try_fast_media_directory(&req, anchor, slot.clone()).await? {
            return Ok(proof);
        }
        if !req.is_current() {
            return Err(native_error());
        }
    }
    if !req.external
        && let RootOnlyOutcome::Resolved(proof) = try_root_only_media_proof(&req, strict_media, slot.clone()).await?
    {
        return Ok(proof);
    }
    if req.external && path == anchor && !verify_external_common_directory(&req, anchor, strict_media).await? {
        return Ok(None);
    }
    if !req.is_current() {
        return Err(native_error());
    }
    if strict_media {
        resolve_strict_media_directory(&req, slot).await
    } else {
        resolve_transcript_media_directory(&req, slot).await
    }
}
