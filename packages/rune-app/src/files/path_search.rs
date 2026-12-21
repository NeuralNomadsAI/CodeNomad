//! Workspace path-search target resolution, query/result admission, and guarded
//! reader activation for on-demand consumers such as the Command Palette.
use crate::{State, backend::Backend};
use codenomad_client::{files::EntryKind, prompt_catalogue::ProjectMatch};
use rune::Tx;
use std::sync::Arc;

const MAX_PATH_SEARCH_QUERY_BYTES: usize = 4096;
const MAX_PATH_SEARCH_RESULTS: usize = 100;

fn is_query_space(ch: char) -> bool {
    ch.is_whitespace() || ch == '\u{FEFF}'
}

/// Validates and trims a path-search query for [`Backend::prompt_files`] so it
/// always hits `GET /api/workspaces/:id/files/search` and never triggers the
/// client's directory-listing fallback (empty query, `.`/`./`, or trailing `/`).
pub(crate) fn path_search_query(raw: &str) -> Option<&str> {
    if raw.len() > MAX_PATH_SEARCH_QUERY_BYTES || raw.contains(['\0', '\r', '\n']) {
        return None;
    }
    let mut query = raw.trim_matches(is_query_space);
    while let Some(rest) = query.strip_prefix("./") {
        query = rest.trim_start_matches(is_query_space);
    }
    if query.is_empty() || query == "." || query.ends_with('/') {
        return None;
    }
    Some(query)
}

/// Resolved, revalidatable Workspace target for on-demand path search and
/// opening in the Workspace file reader.
#[derive(Clone)]
pub(crate) struct WorkspacePathTarget {
    pub(crate) backend: Backend,
    pub(crate) directory: String,
    checkout: String,
    occurrence: Arc<()>,
    instance: Option<String>,
}

impl WorkspacePathTarget {
    /// Verifies that a captured target still matches the live occurrence, tab
    /// instance, backend connection/session, and Workspace checkout.
    pub(crate) fn same_identity(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.occurrence, &other.occurrence)
            && self.instance == other.instance
            && self.backend.same_session_scope(&other.backend)
            && self.backend.session_directory == other.backend.session_directory
            && self.checkout == other.checkout
            && self.directory == other.directory
    }

    /// Checks that a relative path is valid for Workspace preview (matching
    /// `codenomad_client::files::relative`, including rejecting backslashes on
    /// POSIX) and outside protected `.git` entries on the target platform.
    pub(crate) fn is_admissible_path(&self, path: &str) -> bool {
        !path.is_empty()
            && path.len() <= MAX_PATH_SEARCH_QUERY_BYTES
            && !path.contains(['\0', '\\'])
            && !path
                .split('/')
                .any(|segment| matches!(segment, "" | "." | ".."))
            && (self.directory.starts_with('/') || !codenomad_client::absolute_server_path(path))
            && !super::state::is_protected_git_path_for(
                Some(&self.backend.client),
                &self.directory,
                path,
            )
    }

    /// Filters server-ranked [`Backend::prompt_files`] matches, preserving
    /// server order while excluding directories, protected Git paths, and
    /// non-previewable paths (bounded to 100 entries; client `decode_files`
    /// already enforces uniqueness).
    pub(crate) fn filter_matches(&self, matches: Vec<ProjectMatch>) -> Vec<String> {
        matches
            .into_iter()
            .filter(|item| item.kind == EntryKind::File && self.is_admissible_path(&item.path))
            .map(|item| item.path)
            .take(MAX_PATH_SEARCH_RESULTS)
            .collect()
    }
}

/// Resolves the exact Workspace checkout currently selected for the active
/// project occurrence, even when the Files panel is hidden and without
/// requiring an active session. Returns `None` for missing, pending, removed,
/// unauthorized, or inconsistent locations and never falls back to the root.
pub(crate) fn workspace_path_target(s: &State) -> Option<WorkspacePathTarget> {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return None;
    }
    if !super::view::can_preview(s)
        || crate::preview::is_active_sidecar(s)
        || s.placement_pending()
        || crate::git::placement_unconfirmed(s)
    {
        return None;
    }
    let ui = s.files.as_ref()?;
    if ui.stopped
        || !ui.is_active()
        || !ui.is_online()
        || !codenomad_client::history::valid_id(&ui.backend.workspace)
        || ui.backend.client.attestation_revoked()
        || ui.backend.client.server_identity_mismatch()
    {
        return None;
    }
    if let Some(launcher) = s.screen.launcher() {
        if launcher.authentication_required
            || launcher.password_required
            || launcher
                .project
                .as_ref()
                .is_none_or(|project| project.id != ui.backend.workspace)
        {
            return None;
        }
        if let Some(connection) = launcher.connection.as_ref()
            && (connection.client.attestation_revoked()
                || connection.client.server_identity_mismatch()
                || connection.base != ui.backend.base
                || !connection.client.same_connection(&ui.backend.client))
        {
            return None;
        }
        if let Some((_, saved)) = s.workspace.as_ref().and_then(|w| w.active_workspace()) {
            if !launcher.matches_saved_backend(saved)
                || saved
                    .workspace_id
                    .as_deref()
                    .is_some_and(|id| id != ui.backend.workspace)
            {
                return None;
            }
            let is_saved_server = saved
                .backend_id
                .as_deref()
                .is_some_and(|id| !matches!(id, "web" | "external"));
            if is_saved_server {
                let selected = launcher.saved_server.as_ref()?;
                if !crate::settings::multi_backend(s)
                    || launcher
                        .host_version_meta()
                        .is_some_and(|meta| !meta.allows_servers())
                    || !ui.backend.client.relayed()
                    || saved.backend_id.as_deref() != Some(selected.profile.id.as_str())
                    || saved.server_id.is_none()
                    || ui.backend.client.server_identity() != saved.server_id.as_deref()
                {
                    return None;
                }
                if let Some(host) = launcher.host()
                    && (host.client.attestation_revoked()
                        || host.client.server_identity_mismatch()
                        || ui.backend.host_base() != host.base)
                {
                    return None;
                }
            } else {
                if ui.backend.client.relayed() || launcher.saved_server.is_some() {
                    return None;
                }
                if let (Some(expected), Some(actual)) = (
                    saved.server_id.as_deref(),
                    ui.backend.client.server_identity(),
                ) && actual != expected
                {
                    return None;
                }
            }
        }
    }
    if let Some(workspace) = s.workspace.as_ref()
        && workspace.active_session().unwrap_or("") != ui.backend.session
    {
        return None;
    }
    let owner = s.git.owner.as_ref()?;
    if owner.workspace_id() != ui.backend.workspace
        || owner.session_checkout_removed()
        || matches!(
            crate::git::session_checkout(s, &ui.backend),
            crate::git::SessionCheckout::Pending | crate::git::SessionCheckout::Removed
        )
    {
        return None;
    }
    let directory = ui.tree.directory();
    if !codenomad_client::absolute_server_path(directory) {
        return None;
    }
    let checkout = if let Some(tree) = owner.tree() {
        if !codenomad_client::same_server_path(directory, &tree.directory) {
            return None;
        }
        tree.slug.clone()
    } else if crate::git::worktrees_inventory(s).is_some_and(|list| !list.trees.is_empty()) {
        return None;
    } else {
        crate::git::files_checkout(s, directory)?
    };
    Some(WorkspacePathTarget {
        backend: ui.backend.clone(),
        directory: directory.to_owned(),
        checkout,
        occurrence: ui.tree.owner(),
        instance: s
            .workspace
            .as_ref()
            .map(|workspace| workspace.active_key().to_owned()),
    })
}

/// Opens an admitted relative path in the Workspace reader after revalidating
/// the captured target's full identity. Never creates a session, never closes
/// the reader when it already displays the target, preserves unsaved edits and
/// open confirmations, and keeps a detached reader window detached.
pub(crate) fn open_workspace_path(
    s: &mut State,
    target: &WorkspacePathTarget,
    path: &str,
    tx: &mut Tx,
) -> bool {
    let Some(current) = workspace_path_target(s) else {
        return false;
    };
    if !target.same_identity(&current) || !current.is_admissible_path(path) {
        return false;
    }
    let already_open = s.files.as_ref().is_some_and(|ui| {
        ui.reader.target().is_some_and(|open| {
            codenomad_client::same_server_path(&open.directory, &current.directory)
                && open.path == path
        })
    });
    if already_open {
        super::view::finish_open_preview(s, tx);
        return true;
    }
    if s.files
        .as_ref()
        .is_some_and(|ui| ui.document.confirmation().is_some())
    {
        return false;
    }
    let opened = s
        .files
        .as_mut()
        .is_some_and(|ui| ui.open_at(current.directory, path.to_owned(), false, None));
    if opened {
        super::view::finish_open_preview(s, tx);
    }
    opened
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
