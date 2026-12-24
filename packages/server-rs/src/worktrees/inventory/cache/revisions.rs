//! Per-workspace revisions: an authority check is repeated only when an invalidation may
//! concern its own workspace.
use super::InventoryCache;
use crate::App;
use uuid::Uuid;

impl InventoryCache {
    /// Serial of the last invalidation that may concern this workspace.
    fn revision_of(&self, id: Uuid) -> u64 {
        self.concerned.get(&id).copied().unwrap_or(0).max(self.reset)
    }
}

pub(in crate::worktrees) fn workspace_revision(app: &App, workspace_id: Uuid) -> u64 {
    app.linked_events.lock().unwrap().revision_of(workspace_id)
}

pub(in crate::worktrees) fn event_revision(app: &App, workspace_id: Uuid) -> (u64, u64) {
    let cache = app.linked_events.lock().unwrap();
    (cache.revision_of(workspace_id), cache.sse_gen(workspace_id))
}

pub(in crate::worktrees) fn authority_revision(app: &App, workspace_id: Uuid) -> (u64, u64) {
    let cache = app.linked_events.lock().unwrap();
    (
        cache.revision_of(workspace_id),
        cache
            .http_authority
            .get(&workspace_id)
            .and_then(|authority| authority.latest.as_ref())
            .map_or(0, |latest| latest.revision),
    )
}
