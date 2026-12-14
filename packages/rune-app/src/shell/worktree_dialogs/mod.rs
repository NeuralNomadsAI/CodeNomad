//! Linked Git worktree create/delete modals triggered from the composer `Worktree:` selector.
mod actions;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
mod view;

pub(crate) use actions::poll;
pub(crate) use view::{handle_key, overlay};

use crate::{
    State, backend::Backend, catalog::Project, launcher, platform, screen, shell::shortcuts,
    workspace,
};
use codenomad_client::{
    Receiver, bounded,
    git::{Repository, Worktree, Worktrees},
    runtime::Instant as RuntimeInstant,
    session_actions::is_unauthorized,
    transport::WorkspaceEvent,
    worktrees::WorktreeActionError,
};
use rune::{Tx, edit::TextEdit};
use rune_theme_codenomad::shell::notices::worktrees as theme;
use std::{
    collections::HashSet,
    rc::Rc,
    sync::{Arc, Mutex},
    time::Duration as StdDuration,
};

const INVENTORY_RETRY_BACKOFF: StdDuration = StdDuration::from_secs(5);
const INVENTORY_RETRY_MAX_BACKOFF: StdDuration = StdDuration::from_secs(300);
const PASSIVE_INVENTORY_RETRY_CAP: u32 = 5;

const CREATE_INPUT_KEY: &str = "worktree-create-input";
const CREATE_FOCUS: &str = "worktree-create-input/value/input";
const CREATE_CLOSE_KEY: &str = "worktree-create-close";
const DELETE_CLOSE_KEY: &str = "worktree-delete-close";

struct Creation {
    name: String,
    placement: Option<crate::history::Result<launcher::placement::Placement>>,
}

struct CreationReply {
    rx: Receiver<Result<Creation, WorktreeActionError>>,
    origin: launcher::placement::PlacementServer,
    // The guard follows this reply across rebinds and expires only with its own operation.
    family: Arc<Mutex<HashSet<String>>>,
}

impl CreationReply {
    fn pending(&self, backend: &Backend) -> bool {
        self.family.lock().unwrap().contains(&backend.session)
            && self.origin == launcher::placement::server(backend)
    }
}

struct CreateDialog {
    scope: Rc<()>,
    backend: Backend,
    project: Project,
    from_slug: String,
    from_label: String,
    input: TextEdit,
    submitting: bool,
    error: Option<String>,
    flight: Option<CreationReply>,
    return_focus: Option<String>,
}

struct DeleteDialog {
    scope: Rc<()>,
    backend: Backend,
    workspace_id: String,
    selected_slug: String,
    target_gone: bool,
    can_force: bool,
    force: bool,
    submitting: bool,
    error: Option<WorktreeActionError>,
    flight: Option<Receiver<Result<String, WorktreeActionError>>>,
    return_focus: Option<String>,
}

impl DeleteDialog {
    fn select_target(&mut self, slug: String) {
        if self.selected_slug != slug || self.target_gone {
            self.selected_slug = slug;
            self.target_gone = false;
            self.force = false;
            self.error = None;
        }
    }
}

#[derive(Default)]
pub(crate) struct Host {
    scope_key: Option<(String, String, u64)>,
    inventory: Option<Worktrees>,
    inventory_attempted: bool,
    inventory_retry_at: Option<RuntimeInstant>,
    inventory_retry_failures: u32,
    inventory_read: Option<(Backend, Receiver<Result<Worktrees, bool>>)>,
    create: Option<Box<CreateDialog>>,
    detached_creations: Vec<CreationReply>,
    delete: Option<Box<DeleteDialog>>,
    viewport: (f32, f32),
}

impl Host {
    pub(crate) fn placement_pending(&self, backend: &Backend) -> bool {
        self.create.as_ref().is_some_and(|dialog| {
            dialog
                .flight
                .as_ref()
                .is_some_and(|flight| flight.pending(backend))
        }) || self
            .detached_creations
            .iter()
            .any(|flight| flight.pending(backend))
    }

    fn dismiss_create(&mut self) {
        // SessionMoved can rebind the conversation before the placement POST settles.
        if let Some(dialog) = self.create.take()
            && let Some(reply) = dialog.flight
        {
            self.detached_creations.push(reply);
        }
    }

    pub(crate) fn dismiss(&mut self) {
        self.dismiss_create();
        self.delete = None;
    }

    fn reset_scope(&mut self, next: Option<(String, String, u64)>) {
        self.scope_key = next;
        self.inventory = None;
        self.inventory_attempted = false;
        self.inventory_retry_at = None;
        self.inventory_retry_failures = 0;
        self.inventory_read = None;
        self.dismiss();
    }

    fn inventory_retry_delay(failures: u32) -> StdDuration {
        let secs = INVENTORY_RETRY_BACKOFF
            .as_secs()
            .saturating_mul(1u64 << failures.min(6));
        StdDuration::from_secs(secs).min(INVENTORY_RETRY_MAX_BACKOFF)
    }

    fn schedule_inventory_retry(&mut self) {
        let delay = Self::inventory_retry_delay(self.inventory_retry_failures);
        self.inventory_retry_failures = self.inventory_retry_failures.saturating_add(1);
        let dialog_open = self.create.is_some() || self.delete.is_some();
        if dialog_open || self.inventory_retry_failures < PASSIVE_INVENTORY_RETRY_CAP {
            self.inventory_retry_at = Some(RuntimeInstant::now() + delay);
        } else {
            self.inventory_retry_at = None;
        }
    }

    fn removable_trees(&self) -> Vec<&Worktree> {
        let Some(inventory) = &self.inventory else {
            return Vec::new();
        };
        inventory.removable().collect()
    }

    fn label_for_slug(&self, slug: &str) -> String {
        self.inventory
            .as_ref()
            .and_then(|inv| inv.trees.iter().find(|tree| tree.slug == slug))
            .map(tree_display_label)
            .unwrap_or_else(|| slug.to_owned())
    }
}

fn can_force_delete(backend: &Backend) -> bool {
    backend.client.supports("force-worktree-delete")
}

pub(crate) fn on_worktrees_changed(s: &mut State, workspace_id: &str) {
    s.panel_scripts.worktrees_changed(workspace_id);
    let Some((backend, project, _)) = active_scope(s) else {
        return;
    };
    if project.id != workspace_id {
        return;
    }
    s.shell.worktree_dialogs.inventory_attempted = false;
    s.shell.worktree_dialogs.inventory_retry_at = None;
    s.shell.worktree_dialogs.inventory_retry_failures = 0;
    if s.git.owner.is_some() || s.shell.worktree_dialogs.inventory.is_some() {
        start_inventory_read(s, backend, false);
    }
}

fn active_scope(s: &State) -> Option<(Backend, Project, u64)> {
    let l = s.screen.launcher()?;
    if l.authentication_required {
        return None;
    }
    let project = l.project.clone()?;
    let mut backend = l.connection.clone()?;
    backend.workspace = project.id.clone();
    if !s.screen.is_launcher()
        && let Some(session_id) = workspace::active_session(s)
    {
        backend.session = session_id.to_owned();
    }
    Some((backend, project, l.connection_generation()))
}

fn scope_key(backend: &Backend, project: &Project, generation: u64) -> (String, String, u64) {
    (backend.base.clone(), project.id.clone(), generation)
}

fn handle_unauthorized(s: &mut State, backend: &Backend) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = crate::settings::authentication_required(s, backend);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = backend;
        crate::platform::pairing::observe(s);
    }
}

fn blocked_by_higher_modal(s: &State) -> bool {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return true;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if crate::chat::authentication::open(s) {
        return true;
    }
    shortcuts::authentication_required(s)
}

fn tree_display_label(tree: &Worktree) -> String {
    tree.label
        .as_deref()
        .or(tree.branch.as_deref())
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(&tree.slug)
        .to_owned()
}

pub(crate) fn can_create(s: &State) -> bool {
    if !workspace::input_ready(s) || active_scope(s).is_none() {
        return false;
    }
    match &s.shell.worktree_dialogs.inventory {
        Some(inv) => inv.repository == Repository::Git,
        None => crate::git::worktrees_inventory(s)
            .map(|inv| inv.repository == Repository::Git)
            .unwrap_or_else(|| s.git.owner.is_some()),
    }
}

pub(crate) fn can_delete_tree(s: &State) -> bool {
    workspace::input_ready(s) && active_scope(s).is_some()
}

pub(crate) fn can_delete(s: &State) -> bool {
    if !can_delete_tree(s) {
        return false;
    }
    s.shell
        .worktree_dialogs
        .inventory
        .as_ref()
        .or_else(|| crate::git::worktrees_inventory(s))
        .is_some_and(|inv| inv.removable().next().is_some())
}

pub(super) fn deletable_current(s: &State) -> Option<String> {
    let slug = crate::git::placement(s)?;
    if !can_delete_tree(s) || crate::git::placement_unconfirmed(s) {
        return None;
    }
    let inventory = s
        .shell
        .worktree_dialogs
        .inventory
        .as_ref()
        .or_else(|| crate::git::worktrees_inventory(s))?;
    inventory
        .removable()
        .any(|tree| tree.slug == slug)
        .then(|| slug.to_owned())
}

fn sync_inventory_from_git(s: &mut State) {
    if s.shell.worktree_dialogs.inventory.is_none()
        && let Some(inv) = crate::git::worktrees_inventory(s).cloned()
    {
        s.shell.worktree_dialogs.inventory = Some(inv);
        s.shell.worktree_dialogs.inventory_attempted = true;
    }
}

pub(crate) fn is_open(s: &State) -> bool {
    let host = &s.shell.worktree_dialogs;
    host.create
        .as_ref()
        .is_some_and(|d| s.current_scope(&d.scope))
        || host
            .delete
            .as_ref()
            .is_some_and(|d| s.current_scope(&d.scope))
}

pub(crate) fn is_composing(s: &State) -> bool {
    s.shell
        .worktree_dialogs
        .create
        .as_ref()
        .is_some_and(|d| s.current_scope(&d.scope) && d.input.is_composing())
}

pub(crate) fn measure(s: &mut State, [_, _, width, height]: [f32; 4], tx: &mut Tx) -> bool {
    let viewport = &mut s.shell.worktree_dialogs.viewport;
    if *viewport != (width, height) {
        *viewport = (width, height);
        if is_open(s) {
            tx.instant();
        }
        true
    } else {
        false
    }
}

fn start_inventory_read(s: &mut State, backend: Backend, fresh: bool) {
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    let req_backend = backend.clone();
    platform::spawn(async move {
        let result = req_backend
            .git_worktrees(fresh)
            .await
            .map_err(|err| is_unauthorized(err.as_ref()));
        let _ = done_tx.send(result).await;
        wake();
    });
    s.shell.worktree_dialogs.inventory_attempted = true;
    s.shell.worktree_dialogs.inventory_read = Some((backend, done_rx));
}

fn refresh_after_mutation(s: &mut State, workspace_id: &str) {
    crate::git::event(
        s,
        &WorkspaceEvent::WorktreesChanged {
            workspace_id: workspace_id.to_owned(),
        },
    );
    s.shell.worktree_dialogs.inventory_retry_at = None;
    s.shell.worktree_dialogs.inventory_retry_failures = 0;
    if let Some((backend, _, _)) = active_scope(s) {
        start_inventory_read(s, backend, true);
    }
    workspace::schedule_catalogue_refresh(s);
    launcher::list(s, false);
}

pub(crate) fn open_create(s: &mut State, return_focus: Option<String>, tx: &mut Tx) -> bool {
    if is_open(s) || blocked_by_higher_modal(s) || !can_create(s) {
        return false;
    }
    sync_inventory_from_git(s);
    let Some((backend, project, _)) = active_scope(s) else {
        return false;
    };
    let from_slug = crate::git::placement(s).unwrap_or("root").to_owned();
    let from_label = s.shell.worktree_dialogs.label_for_slug(&from_slug);
    let scope = s.input_scope.clone();
    let mut input = TextEdit::new("");
    input.focused = true;
    s.shell.worktree_dialogs.inventory_retry_at = None;
    s.shell.worktree_dialogs.inventory_retry_failures = 0;
    start_inventory_read(s, backend.clone(), true);
    s.shell.worktree_dialogs.dismiss_create();
    s.shell.worktree_dialogs.create = Some(Box::new(CreateDialog {
        scope,
        backend,
        project,
        from_slug,
        from_label,
        input,
        submitting: false,
        error: None,
        flight: None,
        return_focus,
    }));
    tx.focus_when_shown(CREATE_FOCUS, true);
    true
}

pub(crate) fn open_delete(
    s: &mut State,
    selected_slug: String,
    return_focus: Option<String>,
    tx: &mut Tx,
) -> bool {
    if is_open(s) || blocked_by_higher_modal(s) || !can_delete(s) {
        return false;
    }
    sync_inventory_from_git(s);
    let Some((backend, project, _)) = active_scope(s) else {
        return false;
    };
    let removable = s
        .shell
        .worktree_dialogs
        .removable_trees()
        .into_iter()
        .any(|tree| tree.slug == selected_slug);
    if !removable {
        return false;
    }
    let scope = s.input_scope.clone();
    let can_force = can_force_delete(&backend);
    s.shell.worktree_dialogs.inventory_retry_at = None;
    s.shell.worktree_dialogs.inventory_retry_failures = 0;
    start_inventory_read(s, backend.clone(), true);
    s.shell.worktree_dialogs.delete = Some(Box::new(DeleteDialog {
        scope,
        backend,
        workspace_id: project.id,
        selected_slug,
        target_gone: false,
        can_force,
        force: false,
        submitting: false,
        error: None,
        flight: None,
        return_focus,
    }));
    tx.focus_when_shown(theme::DELETE_CANCEL, true);
    true
}

pub(crate) fn close_create(s: &mut State, tx: &mut Tx) {
    if s.shell
        .worktree_dialogs
        .create
        .as_ref()
        .is_some_and(|d| d.submitting)
    {
        return;
    }
    let target = s
        .shell
        .worktree_dialogs
        .create
        .take()
        .and_then(|d| d.return_focus);
    if let Some(target) = target {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

pub(crate) fn close_delete(s: &mut State, tx: &mut Tx) {
    if s.shell
        .worktree_dialogs
        .delete
        .as_ref()
        .is_some_and(|d| d.submitting)
    {
        return;
    }
    let target = s
        .shell
        .worktree_dialogs
        .delete
        .take()
        .and_then(|d| d.return_focus);
    if let Some(target) = target {
        tx.return_focus(target, tx.focus_visible());
    }
    tx.instant();
}

pub(crate) fn observe_git_inventory(s: &mut State, tx: &mut Tx) {
    let Some((backend, project, generation)) = active_scope(s) else {
        return;
    };
    if s.shell.worktree_dialogs.scope_key.as_ref()
        != Some(&scope_key(&backend, &project, generation))
    {
        return;
    }
    if let Some(inventory) = crate::git::worktrees_inventory(s).cloned() {
        let host = &mut s.shell.worktree_dialogs;
        host.inventory = Some(inventory);
        host.inventory_attempted = true;
        host.inventory_retry_at = None;
        host.inventory_retry_failures = 0;
        // A reply from the parallel dialog read must not restore a checkout this inventory lost.
        host.inventory_read = None;
        revoke_missing_delete_target(s, tx);
    }
}

fn revoke_missing_delete_target(s: &mut State, tx: &mut Tx) -> bool {
    let inventory = s.shell.worktree_dialogs.inventory.as_ref();
    let Some(dialog) = s.shell.worktree_dialogs.delete.as_ref() else {
        return false;
    };
    if !s.current_scope(&dialog.scope)
        || inventory.is_none_or(|inv| {
            inv.removable()
                .any(|tree| tree.slug == dialog.selected_slug)
        })
    {
        return false;
    }
    if dialog.submitting || dialog.error.is_some() {
        if let Some(dialog) = s.shell.worktree_dialogs.delete.as_mut() {
            dialog.target_gone = true;
            dialog.force = false;
        }
    } else {
        close_delete(s, tx);
    }
    true
}

#[cfg(test)]
pub(crate) fn fixture_worktrees(s: &mut State, worktrees: Worktrees) {
    if let Some((backend, project, gen_id)) = active_scope(s) {
        s.shell.worktree_dialogs.scope_key = Some(scope_key(&backend, &project, gen_id));
    }
    s.shell.worktree_dialogs.inventory = Some(worktrees);
    s.shell.worktree_dialogs.inventory_attempted = true;
}
