//! Location ownership for `subagent-depth` and `pending-requests`: `WorkspaceManager.getServiceDirectoryForPath` /
//! `ownsLocation` / `getWorktreeIdentityForPath` through `resolveOwnedWorktree` (non-strict, host
//! paths). Unlike the exact `worktrees::owns`/`placement` used by every other prototype route, a
//! subfolder of an owned checkout is admitted, including one that does not exist yet:
//! - the opened folder through any alias is the root;
//! - a physical target outside the opened folder must share its Git common directory
//!   (`sharesGitCommonDirectory`), so links and junctions to foreign folders are refused;
//! - the (virtual) target is then owned by the deepest live checkout whose project folder
//!   contains it (`resolveOwnedWorktreePath`), with one fresh inventory read on a miss.
//! Every location also stays under the authorized scope (`App::scope`). WSL is not ported.
mod git_discovery;
mod media_path;
#[cfg(test)]
mod tests;

pub(crate) use git_discovery::shares_common_directory_strict;
pub use git_discovery::{common_directory, resolve_directory, within};
use git_discovery::{head_cannot_name_repository, repository_root, shares_common_directory};
pub(in crate::worktrees) use git_discovery::{strict_common_directory, strict_non_git_canonical, valid_git_head};
#[cfg(test)]
pub(crate) use media_path::directory_anchor;
pub(in crate::worktrees) use media_path::{FastPlacement, resolve_read_placement};
pub(crate) use media_path::{
    awaited_media_directory, catalogue_owns_event, catalogue_owns_event_if_root_live, media_directory,
    media_directory_with_slot, refresh_after_read, resolve_media_path, resolve_media_path_checked,
};

use crate::{App, Workspace};
use std::path::{Path, PathBuf};
pub struct Owned {
    /// The service directory (`location.directory`).
    pub directory: String,
    /// The checkout the deletion fence identifies it by.
    pub checkout: PathBuf,
}

#[derive(Clone)]
pub(crate) struct DirectoryProof {
    tree: Option<super::inventory::Tree>,
    source: Option<super::inventory::Tree>,
    root: Option<(PathBuf, String)>,
    external: bool,
    media: bool,
    pub(crate) authority: Option<DirectoryAuthority>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct DirectoryAuthority {
    workspace: uuid::Uuid,
    revision: (u64, u64),
}

impl DirectoryAuthority {
    pub(crate) fn capture(app: &App, workspace: &Workspace) -> Self {
        Self { workspace: workspace.id, revision: super::inventory::authority_revision(app, workspace.id) }
    }

    pub(crate) fn current(self, app: &App) -> bool {
        self.revision == super::inventory::authority_revision(app, self.workspace)
    }
}

impl DirectoryProof {
    pub(crate) fn same_checkout(&self, other: &Self) -> bool {
        match (&self.tree, &other.tree) {
            (Some(a), Some(b)) => a.same_physical_checkout(b),
            (None, None) => self.root == other.root,
            _ => false,
        }
    }

    pub(crate) fn live(&self, physical: &Path) -> bool {
        self.live_at(physical, None, false, None)
    }

    pub(crate) fn live_with_canonical_root(&self, physical: &Path, canonical_root: Option<&Path>) -> bool {
        self.live_at(physical, None, false, canonical_root)
    }

    pub(crate) fn is_root_only(&self, root: &Path) -> bool {
        self.tree.is_none() && self.source.is_none() && self.root.as_ref().is_some_and(|(r, _)| r == root)
    }

    pub(crate) fn media_root(root: PathBuf, root_id: String) -> Self {
        Self { tree: None, source: None, root: Some((root, root_id)), external: false, media: true, authority: None }
    }

    pub(super) fn from_media_trees(
        tree: super::inventory::Tree,
        source: Option<super::inventory::Tree>,
        external: bool,
    ) -> Self {
        Self { tree: Some(tree), source, root: None, external, media: true, authority: None }
    }

    pub(crate) fn root_direct() -> Self {
        Self { tree: None, source: None, root: None, external: false, media: false, authority: None }
    }

    pub(crate) fn current(&self, app: &App) -> bool {
        self.authority.is_none_or(|authority| authority.current(app))
    }

    pub(crate) fn history_live(&self, workspace: &Path, physical: &Path) -> bool {
        self.live_at(physical, Some(workspace), false, None)
    }

    fn live_at(
        &self,
        physical: &Path,
        history_root: Option<&Path>,
        receipt: bool,
        canonical_root: Option<&Path>,
    ) -> bool {
        let no_nested_git = |path: &Path, root: &Path| {
            let absent = |path: &Path| {
                std::fs::symlink_metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
            };
            let no_repository = |path: &Path| {
                (absent(&path.join("commondir")) && (absent(&path.join("objects")) || absent(&path.join("refs"))))
                    || head_cannot_name_repository(&path.join("HEAD"))
            };
            path.starts_with(root)
                && path.ancestors().take_while(|ancestor| *ancestor != root && ancestor.starts_with(root)).all(
                    |ancestor| {
                        let marker = ancestor.join(".git");
                        let marker_clear = match std::fs::symlink_metadata(&marker) {
                            Err(error) => error.kind() == std::io::ErrorKind::NotFound,
                            // Git skips incomplete layouts. The external target's
                            // Git common directory is also checked at admission.
                            Ok(meta) if meta.is_dir() => no_repository(&marker),
                            _ => false,
                        };
                        marker_clear && no_repository(ancestor)
                    },
                )
        };
        self.source
            .as_ref()
            .is_none_or(|source| source.contains_live(&source.path) && no_nested_git(&source.path, source.registered()))
            && match &self.tree {
                Some(tree) => {
                    // A checkout of another repository nested inside the opened folder (`!external`)
                    // is intentionally owned under the root's identity per TS `manager.test.ts:225`.
                    // `no_nested_git` applies to external targets and history provenance.
                    (if receipt {
                        tree.contains_receipt_location(physical)
                    } else if self.media {
                        tree.contains_media(physical)
                    } else if history_root.is_some() {
                        tree.contains_history(physical)
                    } else {
                        tree.contains_live(physical)
                    }) && (!(self.external || history_root.is_some()) || no_nested_git(physical, tree.target_root()))
                }
                None => {
                    self.root.as_ref().is_none_or(|(root, id)| {
                        (canonical_root == Some(root.as_path())
                            || crate::fs_util::paths::canonicalize(root).ok().as_deref() == Some(root.as_path()))
                            && crate::fs_util::directory_identity(root).ok().as_deref() == Some(id.as_str())
                            && physical.starts_with(root)
                    }) && (self.media || history_root.is_none_or(|root| no_nested_git(physical, root)))
                }
            }
    }
}

pub(crate) struct ReceiptLocation {
    proof: DirectoryProof,
    directory: String,
    path: PathBuf,
    anchor: PathBuf,
    identity: same_file::Handle,
    inventory: Option<(u64, String)>,
}

impl ReceiptLocation {
    pub(crate) fn live(&self, app: &App, workspace: &Workspace) -> bool {
        resolve_directory(&self.directory).as_ref() == Some(&self.path)
            && existing_directory(&self.path) == Some(self.anchor.as_path())
            && same_file::Handle::from_path(&self.anchor).is_ok_and(|handle| handle == self.identity)
            && self.proof.live_at(&self.path, self.proof.external.then_some(workspace.path.as_path()), true, None)
            && self
                .inventory
                .as_ref()
                .is_none_or(|(at, project)| app.linked_events.lock().unwrap().valid(*at, Some(project)))
    }
}

pub(crate) async fn receipt_location(
    app: &crate::Shared,
    w: &Workspace,
    endpoint: &std::sync::Arc<crate::opencode_wire::Endpoint>,
    directory: &str,
) -> Option<ReceiptLocation> {
    if !crate::fs_util::paths::admits_for(&app.scope, &w.path, directory) {
        return None;
    }
    let path = resolve_directory(directory)?;
    let anchor = existing_directory(&path)?.to_owned();
    let identity = same_file::Handle::from_path(&anchor).ok()?;
    let external = !within(&w.path, &path);
    let mut revision = None;
    let proof = if path == w.path {
        DirectoryProof { external, ..DirectoryProof::root_direct() }
    } else {
        let stamp = app.linked_events.lock().unwrap().stamp();
        match super::inventory::receipt_catalogue(app, w, endpoint).await {
            Some(inventory) => {
                revision = Some((stamp, inventory.project.clone()));
                registered_proof(&inventory, &path, external)?
            }
            None if !external && matches!(crate::diagnostics::suppress(super::root_only(w)).await, Ok(Some(true))) => {
                DirectoryProof { external, ..DirectoryProof::root_direct() }
            }
            None => return None,
        }
    };
    let result = ReceiptLocation { proof, directory: directory.into(), path, anchor, identity, inventory: revision };
    result.live(app, w).then_some(result)
}

pub(super) fn registered_proof(
    inventory: &super::inventory::Catalogue,
    path: &Path,
    external: bool,
) -> Option<DirectoryProof> {
    let root = inventory.get("root").ok()?;
    let tree = inventory
        .trees
        .iter()
        .filter(|tree| tree.contains_receipt_location(path))
        .max_by_key(|tree| tree.path.as_os_str().len())?;
    let source = (tree.registered() != root.registered()).then(|| root.clone());
    Some(DirectoryProof { tree: Some(tree.clone()), source, external, ..DirectoryProof::root_direct() })
}

pub(crate) fn existing_directory(path: &Path) -> Option<&Path> {
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(metadata) => return metadata.is_dir().then_some(ancestor),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(_) => return None,
        }
    }
    None
}

/// Capture the checkout that authorizes an existing folder on the SSE event path using only the
/// isolated registered-only SSE inventory cache (never triggering HTTP `worktree.refresh` or
/// acquiring a new daemon connection, matching TS `manager.ts:485-503`).
pub(crate) async fn capture_event_directory(
    app: &crate::Shared,
    workspace: &Workspace,
    endpoint: &std::sync::Arc<crate::opencode_wire::Endpoint>,
    physical: &Path,
) -> Option<DirectoryProof> {
    if !physical.starts_with(&app.scope) || !physical.is_dir() {
        return None;
    }
    let external = !physical.starts_with(&workspace.path);
    if physical == workspace.path
        || !external && matches!(crate::diagnostics::suppress(super::root_only(workspace)).await, Ok(Some(true)))
    {
        return Some(DirectoryProof { external, ..DirectoryProof::root_direct() });
    }
    if external && !shares_common_directory(&workspace.path, physical).await.ok()? {
        return None;
    }
    let catalogue = super::inventory::receipt_catalogue(app, workspace, endpoint).await?;
    let opened = workspace.path.clone();
    let physical_owned = physical.to_path_buf();
    tokio::task::spawn_blocking(move || {
        if !catalogue.root_live_for(&opened) {
            return None;
        }
        let proof = catalogue_proof(&catalogue, &physical_owned, external, ProofMode::Live)?;
        proof.live(&physical_owned).then_some(proof)
    })
    .await
    .ok()
    .flatten()
}

/// Capture the checkout that authorizes an existing folder, for a final
/// synchronous check alongside the folder's own identity.
pub(crate) async fn capture_directory(app: &App, workspace: &Workspace, physical: &Path) -> Option<DirectoryProof> {
    crate::diagnostics::suppress(capture_directory_in(app, workspace, physical, false, false)).await.ok().flatten()
}

pub(crate) async fn capture_directory_with_refresh(
    app: &App,
    workspace: &Workspace,
    physical: &Path,
    refresh_on_miss: bool,
) -> Result<Option<DirectoryProof>, crate::Error> {
    for _ in 0..4 {
        let authority = DirectoryAuthority::capture(app, workspace);
        let result = capture_directory_in(app, workspace, physical, true, refresh_on_miss).await;
        if authority.current(app) {
            return result.map(|proof| {
                proof.map(|mut proof| {
                    if proof.tree.is_some() {
                        proof.authority = Some(authority);
                    }
                    proof
                })
            });
        }
    }
    Err(super::linked::native_error())
}

async fn capture_directory_in(
    app: &App,
    workspace: &Workspace,
    physical: &Path,
    registered_first: bool,
    refresh_on_miss: bool,
) -> Result<Option<DirectoryProof>, crate::Error> {
    use super::{inventory::ReadMode, linked::native_error};
    if !physical.starts_with(&app.scope) || !physical.is_dir() {
        return Ok(None);
    }
    let external = !physical.starts_with(&workspace.path);
    if physical == workspace.path {
        return Ok(Some(DirectoryProof { external, ..DirectoryProof::root_direct() }));
    }
    if !external {
        let warm_git_root = if !super::exact_root_cache::has_override_env()
            && let Some(super::inventory::HttpSnapshot::Git(cat)) = super::inventory::warm_http_snapshot(app, workspace)
        {
            let opened = workspace.path.clone();
            super::inventory::inventory_read(move || cat.root_live_for(&opened)).await.unwrap_or(false)
        } else {
            false
        };
        if !warm_git_root && super::root_only(workspace).await? == Some(true) {
            return Ok(Some(DirectoryProof { external, ..DirectoryProof::root_direct() }));
        }
    }
    if external && !shares_common_directory(&workspace.path, physical).await.map_err(|_| native_error())? {
        return Ok(None);
    }
    let prove = |catalogue: std::sync::Arc<super::inventory::Catalogue>| {
        let phys = physical.to_path_buf();
        let opened = workspace.path.clone();
        super::inventory::inventory_read(move || {
            let root_live = catalogue.root_live_for(&opened);
            let proof = root_live
                .then(|| catalogue_proof(&catalogue, &phys, external, ProofMode::Live).filter(|p| p.live(&phys)))
                .flatten();
            (proof, root_live)
        })
    };
    let modes =
        if registered_first { &[ReadMode::Registered, ReadMode::Validated][..] } else { &[ReadMode::Validated] };
    for &mode in modes {
        let hit = super::inventory::http_read(app, workspace, mode).await?;
        let Some(catalogue) = hit.snapshot.catalogue() else { return Ok(None) };
        let (proof, root_live) = prove(catalogue).await.map_err(|_| native_error())?;
        if proof.is_some() {
            return Ok(proof);
        }
        if !hit.registered_only {
            if hit.from_cache && (!root_live || (refresh_on_miss && !hit.refreshed_on_miss)) {
                let retry = if root_live { ReadMode::RefreshOnMiss(hit.generation) } else { ReadMode::Fresh };
                let refreshed = super::inventory::http_read(app, workspace, retry).await?;
                let Some(catalogue) = refreshed.snapshot.catalogue() else { return Ok(None) };
                return prove(catalogue).await.map(|(proof, _)| proof).map_err(|_| native_error());
            }
            return Ok(None);
        }
    }
    Ok(None)
}

#[derive(Clone, Copy)]
enum ProofMode {
    Live,
    Media,
    History,
}

fn catalogue_proof(
    catalogue: &super::inventory::Catalogue,
    path: &Path,
    external: bool,
    mode: ProofMode,
) -> Option<DirectoryProof> {
    let root = catalogue.get("root").ok()?;
    let tree = match mode {
        ProofMode::Live => catalogue.deepest_containing(path, false, |tree| tree.contains_live(path)),
        ProofMode::Media => catalogue.deepest_containing(path, true, |tree| tree.contains_media(path)),
        ProofMode::History => catalogue.deepest_containing(path, true, |tree| tree.contains_history(path)),
    }?;
    let source = (external || tree.registered() != root.registered()).then(|| root.clone());
    Some(DirectoryProof {
        tree: Some(tree.clone()),
        source,
        external,
        media: matches!(mode, ProofMode::Media),
        ..DirectoryProof::root_direct()
    })
}

/// Refuses device, verbatim, NT-object and foreign network paths. When `anchor` is itself a
/// validated Windows UNC share (`\\server\share\…`), admits targets on that exact same
/// `(server, share)` (case-insensitive) while still refusing any other server/share or prefix.
fn reject_network_path_against(anchor: Option<&Path>, raw: &str, path: &Path) -> Result<(), ()> {
    if raw.starts_with("//") || raw.starts_with(r"\/") || raw.starts_with(r"/\") || raw.starts_with(r"\??\") {
        return Err(());
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        let same_share = |candidate: &Path| anchor.is_some_and(|a| crate::fs_util::paths::same_unc_share(a, candidate));
        if raw.starts_with("\\\\") && (!crate::fs_util::paths::valid_unc_prefix(raw) || !same_share(Path::new(raw))) {
            return Err(());
        }
        if let Some(Component::Prefix(prefix)) = path.components().next() {
            match prefix.kind() {
                Prefix::UNC(..) if same_share(path) => {}
                Prefix::UNC(..)
                | Prefix::VerbatimUNC(..)
                | Prefix::DeviceNS(..)
                | Prefix::Verbatim(_)
                | Prefix::VerbatimDisk(_) => return Err(()),
                Prefix::Disk(_) => {}
            }
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        if raw.starts_with("\\\\") {
            return Err(());
        }
        let _ = (anchor, path);
        Ok(())
    }
}

pub(crate) struct LoadedOwnership {
    inventory: Option<std::sync::Arc<super::inventory::Catalogue>>,
    directory_only: bool,
    revision: u64,
}

impl LoadedOwnership {
    pub(crate) async fn load(
        app: &crate::Shared,
        w: &Workspace,
        endpoint: &std::sync::Arc<crate::opencode_wire::Endpoint>,
    ) -> Self {
        let revision = app.linked_events.lock().unwrap().stamp();
        let inventory = super::inventory::receipt_catalogue(app, w, endpoint).await;
        let directory_only =
            inventory.is_none() && matches!(crate::diagnostics::suppress(super::root_only(w)).await, Ok(Some(true)));
        Self { inventory, directory_only, revision }
    }

    pub(crate) fn opened_only(app: &App) -> Self {
        Self { inventory: None, directory_only: false, revision: app.linked_events.lock().unwrap().stamp() }
    }

    pub(crate) fn cached(
        app: &App,
        workspace: &Workspace,
        endpoint: &std::sync::Arc<crate::opencode_wire::Endpoint>,
    ) -> Self {
        let cache = app.linked_events.lock().unwrap();
        Self { inventory: cache.cached(workspace.id, endpoint), directory_only: false, revision: cache.stamp() }
    }

    pub(crate) fn complete(&self) -> bool {
        self.inventory.is_some() || self.directory_only
    }

    pub(crate) fn valid(&self, app: &App) -> bool {
        app.linked_events.lock().unwrap().valid(self.revision, self.inventory.as_ref().map(|c| c.project.as_str()))
    }

    pub(crate) fn owns(&self, app: &App, w: &Workspace, directory: &str) -> bool {
        if !crate::fs_util::paths::admits_for(&app.scope, &w.path, directory) {
            return false;
        }
        let Some(path) = resolve_directory(directory) else { return false };
        if existing_directory(&path).is_none() {
            return false;
        }
        let external = !within(&w.path, &path);
        if path == w.path || !external && self.directory_only {
            return true;
        }
        self.inventory
            .as_ref()
            .and_then(|inventory| registered_proof(inventory, &path, external))
            .is_some_and(|proof| proof.live_at(&path, None, true, None))
            && self.valid(app)
    }
}

pub(crate) async fn owns_loaded(
    app: &crate::Shared,
    w: &Workspace,
    endpoint: &std::sync::Arc<crate::opencode_wire::Endpoint>,
    directory: &str,
) -> bool {
    LoadedOwnership::load(app, w, endpoint).await.owns(app, w, directory) && app.native.current(endpoint)
}

/// Request-local validated checkout inventory for history fan-out and provenance.
pub(crate) struct HistoryInventory {
    catalogue: Option<std::sync::Arc<super::inventory::Catalogue>>,
    allow_subfolders: bool,
}

impl HistoryInventory {
    pub(crate) async fn load(
        app: &crate::Shared,
        workspace: &Workspace,
        endpoint: &std::sync::Arc<crate::opencode_wire::Endpoint>,
    ) -> Option<Self> {
        if let Some(allow_subfolders) = crate::diagnostics::suppress(super::root_only(workspace)).await.ok()? {
            return Some(Self { catalogue: None, allow_subfolders });
        }
        Some(Self {
            // Reuse the shared 10-second validated inventory cache (TS `worktree-inventory.ts:13-93`)
            // which refreshes native worktree registrations on cold/invalidated loads.
            catalogue: Some(super::inventory::history_catalogue(app, workspace, endpoint).await?),
            allow_subfolders: true,
        })
    }

    pub(crate) fn directories(&self) -> impl Iterator<Item = &str> {
        self.catalogue.iter().flat_map(|inventory| &inventory.trees).map(|tree| tree.service.as_str())
    }

    pub(crate) fn prove(&self, workspace: &Path, path: &Path) -> Option<DirectoryProof> {
        let external = !path.starts_with(workspace);
        let proof = match &self.catalogue {
            Some(inventory) => catalogue_proof(inventory, path, external, ProofMode::History)?,
            None if !external && (path == workspace || self.allow_subfolders) => {
                DirectoryProof { external, ..DirectoryProof::root_direct() }
            }
            None => return None,
        };
        proof.history_live(workspace, path).then_some(proof)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ResolveMode {
    Validated,
    RegisteredFirst,
    RegisteredOnly,
}

pub async fn resolve(app: &App, w: &Workspace, directory: &str) -> Option<Owned> {
    resolve_checked(app, w, directory, false).await.ok().flatten()
}

/// Memory and Direct channels need the authorized directory, owning workspace, and checkout root,
/// so an exact opened root needs no worktree inventory lookup.
pub(crate) async fn resolve_session_ownership(app: &App, directory: &str) -> Option<(Workspace, Owned)> {
    let workspaces = app.inner.lock().unwrap().workspaces.clone();
    if workspaces.is_empty() {
        return None;
    }
    let anchors: Vec<&Path> = workspaces.iter().map(|w| w.path.as_path()).collect();
    if crate::fs_util::paths::admits_for_any(&app.scope, &anchors, directory)
        && let Ok(path) =
            crate::bench::checked_fixture_path(Path::new(directory)).and_then(crate::fs_util::paths::canonicalize)
        && (app.scope.as_os_str().is_empty() || crate::fs_util::paths::under(&app.scope, &path))
        && let Some(ws) = workspaces.iter().find(|w| w.path == path && app.workspace_current(w))
    {
        let checkout = crate::worktrees::fence::checkout_root(&app.scope, &path);
        return Some((ws.clone(), Owned { directory: path.to_string_lossy().into_owned(), checkout }));
    }

    for w in workspaces {
        if let Some(owned) = resolve(app, &w, directory).await
            && app.workspace_current(&w)
        {
            return Some((w, owned));
        }
    }
    None
}

/// Memory and Direct channels need the authorized directory (and owning workspace ID),
/// so an exact opened root needs no checkout lookup.
pub(crate) async fn resolve_session_owner(app: &App, directory: &str) -> Option<(uuid::Uuid, String)> {
    resolve_session_ownership(app, directory).await.map(|(ws, owned)| (ws.id, owned.directory))
}

pub(crate) async fn resolve_session_directory(app: &App, directory: &str) -> Option<String> {
    resolve_session_owner(app, directory).await.map(|(_, dir)| dir)
}

/// Registered-only ownership (`purpose: "event"` in the TS reference): uses the registered
/// worktree inventory (`ReadMode::Registered`) without triggering full `git worktree list` scans.
pub async fn resolve_registered(app: &App, w: &Workspace, directory: &str) -> Option<Owned> {
    resolve_checked_in(app, w, directory, false, ResolveMode::RegisteredOnly).await.ok().flatten()
}

/// Admits a subfolder under a non-Git workspace root only while the opened root's physical path
/// is unchanged (`inventory::probe_root_checkout`), never following a redirected root symlink.
async fn admit_non_git(root: &Path, resolved: &Path, target_exists: bool, strict: bool) -> Result<Option<Owned>, ()> {
    let root_owned = root.to_path_buf();
    let live = tokio::task::spawn_blocking(move || {
        crate::fs_util::paths::canonicalize(&root_owned).ok().as_ref() == Some(&root_owned)
    })
    .await
    .unwrap_or(false);
    if !live {
        return Err(());
    }
    if strict && !matches!(strict_common_directory(root).await, Ok(None)) {
        return Err(());
    }
    if (!strict || target_exists) && within(root, resolved) {
        return Ok(Some(Owned { directory: resolved.to_string_lossy().into_owned(), checkout: root.to_path_buf() }));
    }
    Ok(None)
}

/// In strict discovery, distinguish a confirmed non-owner from an unreadable checkout.
pub async fn resolve_checked(app: &App, w: &Workspace, directory: &str, strict: bool) -> Result<Option<Owned>, ()> {
    resolve_checked_in(app, w, directory, strict, ResolveMode::Validated).await
}

pub(crate) async fn resolve_prompt(
    app: &App,
    w: &Workspace,
    directory: &str,
) -> Result<Option<(Owned, DirectoryAuthority)>, ()> {
    for _ in 0..4 {
        let authority = DirectoryAuthority::capture(app, w);
        let result = resolve_checked_in(app, w, directory, false, ResolveMode::RegisteredFirst).await;
        if authority.current(app) {
            return result.map(|owner| owner.map(|owner| (owner, authority)));
        }
    }
    Err(())
}

async fn resolve_checked_in(
    app: &App,
    w: &Workspace,
    directory: &str,
    strict: bool,
    mode: ResolveMode,
) -> Result<Option<Owned>, ()> {
    let root = &w.path;
    if !crate::fs_util::paths::admits_for(&app.scope, root, directory) {
        return Ok(None);
    }
    let Ok(path) = crate::bench::checked_fixture_path(Path::new(directory)) else { return Ok(None) };
    let target = match crate::fs_util::paths::canonicalize(path) {
        Ok(path) => Some(path),
        Err(error) if strict && error.kind() != std::io::ErrorKind::NotFound => {
            return if crate::fs_util::paths::admits_scoped_for(&app.scope, root, directory) {
                Err(())
            } else {
                Ok(None)
            };
        }
        Err(_) => None,
    };
    if target.as_ref().is_some_and(|path| !crate::fs_util::paths::admits_canonical(&app.scope, root, path)) {
        return Ok(None);
    }
    if target.as_deref() == Some(root.as_path()) {
        return Ok(Some(Owned {
            directory: root.to_string_lossy().into_owned(),
            checkout: repository_root(root).await,
        }));
    }
    if let Some(t) = &target
        && !t.starts_with(root)
    {
        let shared = if strict {
            shares_common_directory_strict(root, t).await?
        } else {
            shares_common_directory(root, t).await?
        };
        if !shared {
            return Ok(None);
        }
    }
    let resolved = resolve_directory(directory).ok_or(())?;
    if !crate::fs_util::paths::admits_canonical(&app.scope, root, &resolved) {
        return Ok(None);
    }
    use super::inventory::{HttpSnapshot, ReadMode, http_read};
    if matches!(mode, ResolveMode::RegisteredFirst | ResolveMode::RegisteredOnly) {
        let registered = crate::diagnostics::suppress(http_read(app, w, ReadMode::Registered)).await.map_err(|_| ())?;
        let registered_only = registered.registered_only;
        match registered.snapshot {
            HttpSnapshot::Git(catalogue) => {
                let path = resolved.clone();
                let owner = super::inventory::inventory_read(move || {
                    catalogue
                        .deepest_containing(&path, false, |tree| tree.contains_live(&path))
                        .map(|tree| tree.registered().to_path_buf())
                })
                .await
                .map_err(|_| ())?;
                if let Some(checkout) = owner {
                    return Ok(Some(Owned { directory: resolved.to_string_lossy().into_owned(), checkout }));
                }
                if !registered_only || mode == ResolveMode::RegisteredOnly {
                    return Ok(None);
                }
            }
            HttpSnapshot::NonGit => return admit_non_git(root, &resolved, target.is_some(), strict).await,
            HttpSnapshot::MissingGit => return Ok(None),
        }
    }
    let hit = match crate::diagnostics::suppress(http_read(app, w, ReadMode::Validated)).await {
        Ok(hit) => hit,
        Err(_) if strict && matches!(strict_common_directory(root).await, Ok(None)) => return Ok(None),
        Err(_) => return Err(()),
    };
    let catalogue = match hit.snapshot {
        crate::worktrees::linked::HttpSnapshot::Git(catalogue) => catalogue,
        // `MissingGit` (`directoryOnly`) is never a strict absence verdict (TS `worktree-directory.ts:233`).
        crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(()),
        // `NonGit`: Git is installed and the workspace root is not a repository, so subfolders
        // inside the workspace root are owned (`native-worktrees.ts:66`, `worktree-directory.ts:230`).
        // Verify the opened root's physical path is unchanged before admitting `resolved`.
        crate::worktrees::linked::HttpSnapshot::NonGit => {
            return admit_non_git(root, &resolved, target.is_some(), strict).await;
        }
    };
    let (owner, root_live) = {
        let cat = std::sync::Arc::clone(&catalogue);
        let opened = root.clone();
        let res_owned = resolved.clone();
        let check_root = hit.from_cache;
        super::inventory::inventory_read(move || {
            let live = !check_root || cat.root_live_for(&opened);
            let owner = if live {
                cat.deepest_containing(&res_owned, false, |t| t.contains_live(&res_owned))
                    .map(|t| t.registered().to_path_buf())
            } else {
                None
            };
            (owner, live)
        })
        .await
        .unwrap_or((None, false))
    };
    if let Some(checkout) = owner {
        return Ok(Some(Owned { directory: resolved.to_string_lossy().into_owned(), checkout }));
    }
    if hit.from_cache && (!root_live || !hit.refreshed_on_miss) {
        let retry_mode = if root_live {
            crate::worktrees::linked::ReadMode::RefreshOnMiss(hit.generation)
        } else {
            crate::worktrees::linked::ReadMode::Fresh
        };
        let refreshed =
            match crate::diagnostics::suppress(crate::worktrees::linked::http_read(app, w, retry_mode)).await {
                Ok(hit) => hit,
                Err(_) if strict && matches!(strict_common_directory(root).await, Ok(None)) => return Ok(None),
                Err(_) => return Err(()),
            };
        let catalogue = match refreshed.snapshot {
            crate::worktrees::linked::HttpSnapshot::Git(catalogue) => catalogue,
            crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(()),
            crate::worktrees::linked::HttpSnapshot::NonGit => {
                return admit_non_git(root, &resolved, target.is_some(), strict).await;
            }
        };
        let res_owned = resolved.clone();
        let owner = super::inventory::inventory_read(move || {
            catalogue
                .deepest_containing(&res_owned, false, |t| t.contains_live(&res_owned))
                .map(|t| t.registered().to_path_buf())
        })
        .await
        .unwrap_or(None);
        if let Some(checkout) = owner {
            return Ok(Some(Owned { directory: resolved.to_string_lossy().into_owned(), checkout }));
        }
    }
    Ok(None)
}
