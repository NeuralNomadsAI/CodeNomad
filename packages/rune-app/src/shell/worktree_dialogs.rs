//! Linked Git worktree create/delete modals triggered from the composer `Worktree:` selector.
use crate::{
    State,
    backend::Backend,
    catalog::Project,
    launcher, platform, screen,
    shell::{
        notifications::{self, Category},
        shortcuts,
    },
    strings::{locale, t, with_locale},
    workspace,
};
use codenomad_client::{
    Receiver, TryRecvError, bounded,
    git::{Repository, Worktree, Worktrees},
    runtime::Instant as RuntimeInstant,
    session_actions::is_unauthorized,
    transport::WorkspaceEvent,
    worktrees::{
        WorktreeActionError, WorktreeDeleteErrorKind, sanitize_error_message,
        valid_new_worktree_slug,
    },
};
use rune::{El, Key, KeyEvent, Mods, Tx, edit::TextEdit};
use rune_theme_codenomad::{
    catalogue, field_kit, layout,
    shell::notices::worktrees::{self as theme, DeleteErrorView, WorktreeOption},
};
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

fn submit_create(s: &mut State, tx: &mut Tx) {
    let valid = s.shell.worktree_dialogs.create.as_ref().is_some_and(|d| {
        s.current_scope(&d.scope) && !d.submitting && valid_new_worktree_slug(&d.input.text)
    });
    if !valid {
        return;
    }
    let can_place_now = crate::git::can_place(s);
    let Some(dialog) = s.shell.worktree_dialogs.create.as_mut() else {
        return;
    };
    let slug = dialog.input.text.trim().to_owned();
    let from_slug = dialog.from_slug.clone();
    let backend = dialog.backend.clone();
    let project = dialog.project.clone();
    let should_place = !backend.session.is_empty() && can_place_now;
    dialog.submitting = true;
    dialog.error = None;
    let (done_tx, done_rx) = bounded(1);
    let flight = CreationReply {
        rx: done_rx,
        origin: launcher::placement::server(&backend),
        family: Default::default(),
    };
    let origin = flight.origin.clone();
    let family = flight.family.clone();
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = async {
            let created = backend.create_worktree(&slug, &from_slug).await?;
            let placement = if should_place {
                Some(
                    launcher::placement::move_family(
                        origin,
                        &backend,
                        &project,
                        &backend.session,
                        &from_slug,
                        &created.slug,
                        |members| *family.lock().unwrap() = members.clone(),
                    )
                    .await,
                )
            } else {
                None
            };
            let name = created
                .branch
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(slug);
            Ok(Creation { name, placement })
        }
        .await;
        let _ = done_tx.send(result).await;
        wake();
    });
    dialog.flight = Some(flight);
    tx.instant();
}

fn confirm_delete(s: &mut State, target: &str, tx: &mut Tx) {
    let valid = s.shell.worktree_dialogs.delete.as_ref().is_some_and(|d| {
        s.current_scope(&d.scope)
            && !d.submitting
            && !d.target_gone
            && d.selected_slug == target
            && s.shell
                .worktree_dialogs
                .removable_trees()
                .iter()
                .any(|tree| tree.slug == target)
    });
    if !valid {
        return;
    }
    let Some(dialog) = s.shell.worktree_dialogs.delete.as_mut() else {
        return;
    };
    let slug = dialog.selected_slug.clone();
    let force = dialog.can_force && dialog.force;
    let backend = dialog.backend.clone();
    dialog.submitting = true;
    dialog.error = None;
    let (done_tx, done_rx) = bounded(1);
    let wake = s.wake.clone();
    platform::spawn(async move {
        let result = backend.delete_worktree(&slug, force).await.map(|()| slug);
        let _ = done_tx.send(result).await;
        wake();
    });
    dialog.flight = Some(done_rx);
    tx.instant();
}

fn copy_delete_error(s: &mut State, sanitized: bool, tx: &mut Tx) {
    let Some(raw) = s
        .shell
        .worktree_dialogs
        .delete
        .as_ref()
        .and_then(|d| d.error.as_ref())
        .map(|err| {
            if err.message.trim().is_empty() {
                t("instanceShell.worktree.delete.error.fallback").to_owned()
            } else {
                err.message.clone()
            }
        })
    else {
        return;
    };
    let payload = if sanitized {
        sanitize_error_message(&raw)
    } else {
        raw
    };
    if payload.trim().is_empty() {
        notifications::emit(
            s,
            Category::Copy,
            None,
            t("instanceShell.worktree.delete.error.copyFailure"),
        );
        return;
    }
    tx.copy(payload);
    let key = if sanitized {
        "instanceShell.worktree.delete.error.copySanitizedSuccess"
    } else {
        "instanceShell.worktree.delete.error.copySuccess"
    };
    notifications::emit(s, Category::Copy, None, t(key));
}

fn cause_and_next_step_keys(
    kind: WorktreeDeleteErrorKind,
    can_force: bool,
) -> (&'static str, &'static str) {
    match kind {
        WorktreeDeleteErrorKind::LocalChanges => (
            "instanceShell.worktree.delete.error.cause.localChanges",
            if can_force {
                "instanceShell.worktree.delete.error.nextStep.localChanges"
            } else {
                "instanceShell.worktree.delete.error.nextStep.unknown"
            },
        ),
        WorktreeDeleteErrorKind::InUse => (
            "instanceShell.worktree.delete.error.cause.inUse",
            "instanceShell.worktree.delete.error.nextStep.inUse",
        ),
        WorktreeDeleteErrorKind::NotFound => (
            "instanceShell.worktree.delete.error.cause.notFound",
            "instanceShell.worktree.delete.error.nextStep.notFound",
        ),
        WorktreeDeleteErrorKind::PermissionDenied => (
            "instanceShell.worktree.delete.error.cause.permissionDenied",
            "instanceShell.worktree.delete.error.nextStep.permissionDenied",
        ),
        WorktreeDeleteErrorKind::Unknown => (
            "instanceShell.worktree.delete.error.cause.unknown",
            "instanceShell.worktree.delete.error.nextStep.unknown",
        ),
    }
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

pub(crate) fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    let active = active_scope(s);
    let next_key = active
        .as_ref()
        .map(|(backend, project, gen_id)| scope_key(backend, project, *gen_id));
    if s.shell.worktree_dialogs.scope_key != next_key {
        s.shell.worktree_dialogs.reset_scope(next_key);
        changed = true;
    }

    let dialog_open =
        s.shell.worktree_dialogs.create.is_some() || s.shell.worktree_dialogs.delete.is_some();
    if !dialog_open
        && s.shell.worktree_dialogs.inventory_retry_failures >= PASSIVE_INVENTORY_RETRY_CAP
    {
        s.shell.worktree_dialogs.inventory_retry_at = None;
    }

    let should_retry_inventory = s
        .shell
        .worktree_dialogs
        .inventory_retry_at
        .is_some_and(|at| RuntimeInstant::now() >= at);
    if should_retry_inventory {
        s.shell.worktree_dialogs.inventory_retry_at = None;
        s.shell.worktree_dialogs.inventory_attempted = false;
    }

    if let Some((backend, _, _)) = &active
        && s.git.owner.is_some()
        && !s.shell.worktree_dialogs.inventory_attempted
        && s.shell.worktree_dialogs.inventory_read.is_none()
    {
        start_inventory_read(s, backend.clone(), false);
    }

    if let Some((backend, rx)) = s.shell.worktree_dialogs.inventory_read.take() {
        match rx.try_recv() {
            Ok(Ok(worktrees)) => {
                let updated = s.shell.worktree_dialogs.inventory.as_ref() != Some(&worktrees);
                let git_differs = crate::git::worktrees_inventory(s) != Some(&worktrees);
                s.shell.worktree_dialogs.inventory_retry_at = None;
                s.shell.worktree_dialogs.inventory_retry_failures = 0;
                s.shell.worktree_dialogs.inventory = Some(worktrees);
                if git_differs {
                    crate::git::fence_older_worktree_read(s, &backend);
                }
                changed |= updated | revoke_missing_delete_target(s, tx);
            }
            Ok(Err(unauthorized)) => {
                if unauthorized {
                    handle_unauthorized(s, &backend);
                } else {
                    s.shell.worktree_dialogs.schedule_inventory_retry();
                }
            }
            Err(TryRecvError::Empty) => {
                s.shell.worktree_dialogs.inventory_read = Some((backend, rx));
            }
            Err(TryRecvError::Closed) => {
                s.shell.worktree_dialogs.schedule_inventory_retry();
            }
        }
    }

    if let Some(dialog) = s.shell.worktree_dialogs.create.as_ref()
        && (!s.current_scope(&dialog.scope)
            || active.as_ref().is_none_or(|(backend, _, _)| {
                !backend.client.same_connection(&dialog.backend.client)
            }))
    {
        s.shell.worktree_dialogs.dismiss_create();
        changed = true;
    }
    s.shell.worktree_dialogs.detached_creations.retain(|reply| {
        match reply.rx.try_recv() {
            Err(TryRecvError::Empty) => return true,
            Ok(Ok(Creation {
                placement: Some(Ok(launcher::placement::Placement::Held(origin, hold))),
                ..
            })) => {
                s.git.hold_placement_for(origin, hold);
            }
            _ => {}
        }
        changed = true;
        false
    });
    if let Some(dialog) = s.shell.worktree_dialogs.delete.as_ref()
        && !s.current_scope(&dialog.scope)
    {
        s.shell.worktree_dialogs.delete = None;
        changed = true;
    }

    if let Some(flight_result) = s.shell.worktree_dialogs.create.as_mut().and_then(|dialog| {
        let flight = dialog.flight.as_ref()?;
        match flight.rx.try_recv() {
            Ok(res) => {
                dialog.flight = None;
                Some(res)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Closed) => {
                dialog.flight = None;
                Some(Err(WorktreeActionError {
                    status: None,
                    code: None,
                    message: String::new(),
                    unauthorized: false,
                }))
            }
        }
    }) {
        changed = true;
        match flight_result {
            Ok(Creation { name, placement }) => {
                let dialog = s.shell.worktree_dialogs.create.take().unwrap();
                let placed = match placement {
                    None => true,
                    Some(Ok(outcome)) => outcome.apply_created(s, tx),
                    Some(Err(error)) if is_unauthorized(error.as_ref()) => {
                        handle_unauthorized(s, &dialog.backend);
                        return true;
                    }
                    Some(Err(_)) => false,
                };
                refresh_after_mutation(s, &dialog.project.id);
                if let Some(target) = dialog.return_focus {
                    tx.return_focus(target, tx.focus_visible());
                }
                let loc = crate::settings::app_locale(s);
                with_locale(loc, || {
                    let message = catalogue::format(
                        loc,
                        "instanceShell.worktree.create.success",
                        &[("slug", &name)],
                    );
                    if placed {
                        notifications::emit(s, Category::Settings, None, message);
                    } else {
                        notifications::emit_outcome(
                            s,
                            Category::Settings,
                            Some(message),
                            t("sessionList.worktreeMove.error"),
                            true,
                        );
                    }
                });
            }
            Err(err) => {
                if err.unauthorized {
                    if let Some(dialog) = s.shell.worktree_dialogs.create.take() {
                        handle_unauthorized(s, &dialog.backend);
                    }
                } else {
                    let loc = crate::settings::app_locale(s);
                    let display = with_locale(loc, || {
                        if err.is_nested_folder_unavailable() {
                            t("instanceShell.worktree.create.nestedFolderUnavailable").to_owned()
                        } else if err.message.trim().is_empty() {
                            t("instanceShell.worktree.create.error").to_owned()
                        } else {
                            err.message.clone()
                        }
                    });
                    if let Some(dialog) = s.shell.worktree_dialogs.create.as_mut() {
                        dialog.submitting = false;
                        dialog.error = Some(display);
                    }
                }
            }
        }
    }

    if let Some(flight_result) = s.shell.worktree_dialogs.delete.as_mut().and_then(|dialog| {
        let rx = dialog.flight.as_ref()?;
        match rx.try_recv() {
            Ok(res) => {
                dialog.flight = None;
                Some(res)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Closed) => {
                dialog.flight = None;
                Some(Err(WorktreeActionError {
                    status: None,
                    code: None,
                    message: String::new(),
                    unauthorized: false,
                }))
            }
        }
    }) {
        changed = true;
        match flight_result {
            Ok(slug) => {
                let display_name = s.shell.worktree_dialogs.label_for_slug(&slug);
                let done = s.shell.worktree_dialogs.delete.take();
                if let Some(dialog) = done {
                    refresh_after_mutation(s, &dialog.workspace_id);
                    if let Some(target) = dialog.return_focus {
                        tx.return_focus(target, tx.focus_visible());
                    }
                }
                let loc = crate::settings::app_locale(s);
                with_locale(loc, || {
                    let message = catalogue::format(
                        loc,
                        "instanceShell.worktree.delete.success",
                        &[("slug", &display_name)],
                    );
                    notifications::emit(s, Category::Settings, None, message);
                });
            }
            Err(err) => {
                let workspace_id = s
                    .shell
                    .worktree_dialogs
                    .delete
                    .as_ref()
                    .map(|d| d.workspace_id.clone());
                if err.unauthorized {
                    if let Some(dialog) = s.shell.worktree_dialogs.delete.take() {
                        handle_unauthorized(s, &dialog.backend);
                    }
                } else {
                    if let Some(dialog) = s.shell.worktree_dialogs.delete.as_mut() {
                        dialog.submitting = false;
                        dialog.error = Some(err);
                    }
                    if let Some(workspace_id) = workspace_id {
                        refresh_after_mutation(s, &workspace_id);
                    }
                }
            }
        }
    }

    if changed {
        tx.instant();
    }
    changed
}

pub(crate) fn handle_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !is_open(s) || is_composing(s) || blocked_by_higher_modal(s) {
        return false;
    }
    if event.mods == Mods::default() && event.key == Key::Escape {
        if !tx.key_repeat() {
            if s.shell.worktree_dialogs.create.is_some() {
                close_create(s, tx);
            } else {
                close_delete(s, tx);
            }
        }
        return true;
    }
    if s.shell.worktree_dialogs.create.is_some()
        && event.mods == Mods::default()
        && event.key == Key::Enter
        && !matches!(tx.focused(), Some(CREATE_CLOSE_KEY | theme::CREATE_CANCEL))
    {
        if !tx.key_repeat() {
            submit_create(s, tx);
        }
        return true;
    }
    false
}

pub(crate) fn overlay(s: &State) -> Option<El> {
    if !is_open(s) || blocked_by_higher_modal(s) {
        return None;
    }
    let render_locale = locale();
    let viewport = s.shell.worktree_dialogs.viewport;
    if let Some(dialog) = s.shell.worktree_dialogs.create.as_ref() {
        let scope = dialog.scope.clone();
        let input = layout::hinted_field(
            &dialog.input,
            t("instanceShell.worktree.create.placeholder"),
        )
        .label(t("instanceShell.worktree.create.name"))
        .autofill(rune::Autofill::Off)
        .on_edit({
            let scope = scope.clone();
            move |s: &mut State| {
                if s.current_scope(&scope)
                    && let Some(d) = s.shell.worktree_dialogs.create.as_mut()
                {
                    &mut d.input
                } else {
                    &mut s.rejected_edit
                }
            }
        })
        .on_change(screen::action_tx(&scope, |s, _| {
            if let Some(d) = s.shell.worktree_dialogs.create.as_mut() {
                d.error = None;
            }
        }))
        .on_key({
            let scope = scope.clone();
            move |s: &mut State, event, tx| {
                s.current_scope(&scope) && with_locale(render_locale, || handle_key(s, event, tx))
            }
        })
        .on_submit(screen::action_tx(&scope, |s, tx| {
            with_locale(render_locale, || submit_create(s, tx));
        }))
        .build(&field_kit(layout::dark()))
        .key(CREATE_INPUT_KEY);
        use rune_theme_codenomad::window_control::{CloseKind, close_button};
        let close_control = close_button(
            CloseKind::Window,
            t("toastHistory.close"),
            screen::action_tx(&scope, close_create),
        )
        .key(CREATE_CLOSE_KEY);
        let confirm_disabled = dialog.submitting || !valid_new_worktree_slug(&dialog.input.text);
        let from_label = if s.shell.worktree_dialogs.inventory.is_some() {
            s.shell.worktree_dialogs.label_for_slug(&dialog.from_slug)
        } else {
            dialog.from_label.clone()
        };
        let source_summary = catalogue::format(
            render_locale,
            "sessionList.worktree.tooltip",
            &[("worktree", &from_label)],
        );
        return Some(theme::create_dialog(
            t("instanceShell.worktree.create.fromCurrentBranch"),
            t("instanceShell.worktree.create.description"),
            &source_summary,
            t("instanceShell.worktree.create.name"),
            input,
            dialog.error.as_deref(),
            close_control,
            t("alertDialog.actions.cancel"),
            t("instanceShell.worktree.create.action"),
            confirm_disabled,
            dialog.submitting,
            viewport,
            {
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            },
            screen::action_tx(&scope, close_create),
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || submit_create(s, tx));
            }),
        ));
    }

    if let Some(dialog) = s.shell.worktree_dialogs.delete.as_ref() {
        let scope = dialog.scope.clone();
        let target = dialog.selected_slug.clone();
        let trees = s.shell.worktree_dialogs.removable_trees();
        let owned_labels: Vec<(String, String)> = trees
            .iter()
            .map(|tree| (tree.slug.clone(), tree_display_label(tree)))
            .collect();
        let options: Vec<WorktreeOption<'_>> = owned_labels
            .iter()
            .map(|(slug, label)| WorktreeOption {
                slug,
                label,
                selected: *slug == dialog.selected_slug,
            })
            .collect();
        let selected_label = s
            .shell
            .worktree_dialogs
            .label_for_slug(&dialog.selected_slug);
        let target_summary = catalogue::format(
            render_locale,
            "instanceShell.worktree.delete.target",
            &[("slug", &selected_label)],
        );
        let error_view = dialog.error.as_ref().map(|err| {
            let (cause_key, next_key) =
                cause_and_next_step_keys(err.delete_kind(), dialog.can_force);
            let raw = if err.message.trim().is_empty() {
                t("instanceShell.worktree.delete.error.fallback")
            } else {
                err.message.as_str()
            };
            DeleteErrorView {
                title: t("instanceShell.worktree.delete.error.title"),
                cause_label: t("instanceShell.worktree.delete.error.causeLabel"),
                cause: t(cause_key),
                next_step_label: t("instanceShell.worktree.delete.error.nextStepLabel"),
                next_step: t(next_key),
                raw_message: raw,
                copy_raw_label: t("instanceShell.worktree.delete.error.copyRaw"),
                copy_sanitized_label: t("instanceShell.worktree.delete.error.copySanitized"),
            }
        });
        use rune_theme_codenomad::window_control::{CloseKind, close_button};
        let close_control = close_button(
            CloseKind::Window,
            t("toastHistory.close"),
            screen::action_tx(&scope, close_delete),
        )
        .key(DELETE_CLOSE_KEY);
        let confirm_disabled = dialog.submitting
            || dialog.target_gone
            || !trees.iter().any(|tree| tree.slug == target);
        return Some(theme::delete_dialog(
            t("instanceShell.worktree.delete.action"),
            t("instanceShell.worktree.delete.description"),
            &target_summary,
            &options,
            dialog.can_force && !dialog.target_gone,
            dialog.force,
            t("instanceShell.worktree.delete.force"),
            error_view,
            close_control,
            t("alertDialog.actions.cancel"),
            t("instanceShell.worktree.delete.action"),
            confirm_disabled,
            dialog.submitting,
            viewport,
            {
                let scope = scope.clone();
                move |s: &mut State, slug: String, tx: &mut Tx| {
                    if s.current_scope(&scope)
                        && slug != "root"
                        && let Some(d) = s.shell.worktree_dialogs.delete.as_mut()
                        && !d.submitting
                    {
                        d.select_target(slug);
                        tx.instant();
                    }
                }
            },
            {
                let target = target.clone();
                screen::action(&scope, move |s| {
                    if let Some(d) = s.shell.worktree_dialogs.delete.as_mut()
                        && d.can_force
                        && !d.target_gone
                        && !d.submitting
                        && d.selected_slug == target
                    {
                        d.force = !d.force;
                    }
                })
            },
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || copy_delete_error(s, false, tx));
            }),
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || copy_delete_error(s, true, tx));
            }),
            {
                let scope = scope.clone();
                move |s: &mut State, event, tx| {
                    s.current_scope(&scope)
                        && with_locale(render_locale, || handle_key(s, event, tx))
                }
            },
            screen::action_tx(&scope, close_delete),
            screen::action_tx(&scope, move |s, tx| {
                with_locale(render_locale, || confirm_delete(s, &target, tx));
            }),
        ));
    }

    None
}

#[cfg(test)]
pub(crate) fn fixture_worktrees(s: &mut State, worktrees: Worktrees) {
    if let Some((backend, project, gen_id)) = active_scope(s) {
        s.shell.worktree_dialogs.scope_key = Some(scope_key(&backend, &project, gen_id));
    }
    s.shell.worktree_dialogs.inventory = Some(worktrees);
    s.shell.worktree_dialogs.inventory_attempted = true;
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::{gallery::shell::fixture, init, strings};
    use rune::{Cx, Env, Runtime};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::{Duration, Instant},
    };

    fn english(s: &State, cx: &mut Cx<State>) -> El {
        strings::with_locale("en", || crate::view(s, cx))
    }

    fn settle(rt: &mut Runtime<State>) {
        for _ in 0..6 {
            rt.frame(1.0 / 60.0);
        }
    }

    fn click(rt: &mut Runtime<State>, key: &str) {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing key {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(rt);
    }

    struct MockRouterGuard {
        addr: std::net::SocketAddr,
        stop: Arc<std::sync::atomic::AtomicBool>,
        handle: Option<thread::JoinHandle<()>>,
    }

    impl Drop for MockRouterGuard {
        fn drop(&mut self) {
            self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
            let _ = std::net::TcpStream::connect(self.addr);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn mock_router(
        handler: impl Fn(&str) -> (&'static str, String) + Send + 'static,
        _max_requests: usize,
    ) -> (String, Arc<Mutex<Vec<String>>>, MockRouterGuard) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socket_addr = listener.local_addr().unwrap();
        let addr = format!("http://{socket_addr}/");
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_bg = seen.clone();
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_bg = stop.clone();
        let handle = thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                if stop_bg.load(std::sync::atomic::Ordering::SeqCst) {
                    break;
                }
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let first_line = req.lines().next().unwrap_or("");
                seen_bg.lock().unwrap().push(req.clone());
                let (status, body) = handler(first_line);
                let mime = if first_line.starts_with("GET /api/events") {
                    "text/event-stream"
                } else {
                    "application/json"
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {mime}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });
        (
            addr,
            seen,
            MockRouterGuard {
                addr: socket_addr,
                stop,
                handle: Some(handle),
            },
        )
    }

    fn ready_state_with_server(base: &str, trees: Vec<Worktree>) -> State {
        let mut s = init();
        fixture(&mut s);
        let project = s.screen.launcher().unwrap().project.clone().unwrap();
        let mut backend = Backend::unauthenticated(base).unwrap();
        backend.workspace = project.id.clone();
        backend.session = "ses-1".into();
        if let Some(l) = s.screen.launcher_mut() {
            l.connection = Some(backend.clone());
        }
        let mut ui = workspace::Ui::new();
        ui.mark_ready();
        s.workspace = Some(ui);
        s.phase = crate::Phase::Ready;
        workspace::opened(&mut s, &project);
        let _ = workspace::bound(&mut s, &backend);
        let mut agent = crate::agent::Ui::new(crate::agent::start(backend.clone(), s.wake.clone()));
        agent.fixture_ready();
        s.agent = Some(agent);
        crate::git::connected(&mut s, &backend);
        let worktrees = Worktrees {
            repository: Repository::Git,
            default_directory: None,
            non_removable: Default::default(),
            trees,
        };
        crate::git::fixture_inventory(&mut s, worktrees.clone());
        crate::settings::fixture_config(&mut s, base, serde_json::json!({}));
        crate::settings::fixture_appearance(&mut s, "codenomad-light", "codenomad-dark", "auto");
        fixture_worktrees(&mut s, worktrees);
        s
    }

    fn sample_trees() -> Vec<Worktree> {
        vec![
            Worktree {
                slug: "root".into(),
                label: Some("main".into()),
                directory: "/repo".into(),
                service_directory: None,
                branch: Some("main".into()),
                head: None,
                missing: false,
            },
            Worktree {
                slug: "feat-wt".into(),
                label: Some("feat-wt".into()),
                directory: "/repo/.codenomad/worktrees/feat-wt".into(),
                service_directory: None,
                branch: Some("feat-wt".into()),
                head: None,
                missing: false,
            },
        ]
    }

    #[test]
    fn fresh_inventory_never_changes_the_confirmed_delete_target() {
        let (base, seen, _handle) = mock_router(
            |_| {
                (
                    "200 OK",
                    r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[
                    {"slug":"root","directory":"/repo"},
                    {"slug":"other","directory":"/repo/other"},
                    {"slug":"main","directory":"/main","removable":false}
                ]}"#
                    .into(),
                )
            },
            5,
        );
        let mut s = ready_state_with_server(&base, sample_trees());
        let mut tx = Tx::default();
        assert!(open_delete(&mut s, "feat-wt".into(), None, &mut tx));
        let deadline = Instant::now() + Duration::from_secs(3);
        while s.shell.worktree_dialogs.inventory_read.is_some() {
            assert!(Instant::now() < deadline);
            poll(&mut s, &mut tx);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(s.shell.worktree_dialogs.delete.is_none());
        let removable = s.shell.worktree_dialogs.removable_trees();
        assert_eq!(
            removable
                .iter()
                .map(|tree| tree.slug.as_str())
                .collect::<Vec<_>>(),
            ["other"]
        );
        confirm_delete(&mut s, "feat-wt", &mut tx);
        confirm_delete(&mut s, "other", &mut tx);
        assert!(s.shell.worktree_dialogs.delete.is_none());
        assert!(
            !seen
                .lock()
                .unwrap()
                .iter()
                .any(|req| req.starts_with("DELETE "))
        );
    }

    fn creation_reply(line: &str, moved: &std::cell::Cell<bool>) -> serde_json::Value {
        use serde_json::json;
        let target = "/repo/.codenomad/worktrees/wt-new";
        let directory = if moved.get() { target } else { "/repo" };
        let root = json!({"id":"ses-1","title":"Root","location":{"directory":directory},
            "listWorktreeSlug": if moved.get() { "wt-new" } else { "root" }});
        if line.starts_with("POST ") && line.contains("/worktrees ") {
            json!({"slug":"wt-new","directory":target,"branch":"wt-new"})
        } else if line.starts_with("POST ") && line.contains("/sessions/ses-1/worktree ") {
            moved.set(true);
            json!({"worktreeSlug":"wt-new","rootSessionId":"ses-1","sessionIds":["ses-1","ses-child"]})
        } else if line.contains("/instance/api/location?") {
            json!({"data":{"directory":"/repo","project":{"id":"proj-1"}}})
        } else if line.contains("/instance/api/session/ses-1 ") {
            json!({"data":root})
        } else if line.contains("/instance/api/session?project=proj-1") {
            json!({"data":[root,{"id":"ses-child","parentID":"ses-1","location":{"directory":directory}}],"cursor":{}})
        } else if line.contains("/session/active?") {
            json!({"data":{}})
        } else if line.contains("/worktrees") {
            json!({"gitAvailable":true,"isGitRepo":true,"worktrees":[
                {"slug":"root","branch":"main","directory":"/repo"},
                {"slug":"wt-new","branch":"wt-new","directory":target}]})
        } else {
            json!({"sessions":[]})
        }
    }

    #[test]
    fn create_worktree_from_composer_selector_validates_posts_and_closes() {
        let moved = std::cell::Cell::new(false);
        let (base, seen, _handle) = mock_router(
            move |line| {
                let status = if line.starts_with("POST ") && line.contains("/worktrees ") {
                    "201 Created"
                } else {
                    "200 OK"
                };
                (status, creation_reply(line, &moved).to_string())
            },
            16,
        );
        let s = ready_state_with_server(&base, sample_trees());
        let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
        rt.on_key =
            Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
        rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
        settle(&mut rt);

        // SH15: no invented worktree footer bar at the bottom of the sessions sidebar.
        assert!(rt.find("worktree-sidebar-bar").is_none());
        assert!(rt.find("worktree-create-open").is_none());
        assert!(rt.find("worktree-delete-open").is_none());

        // Create action lives inside the composer `Worktree:` selector menu.
        click(&mut rt, rune_theme_codenomad::composer::WORKTREE_TRIGGER);
        assert!(
            rt.find(rune_theme_codenomad::composer::WORKTREE_MENU)
                .is_some()
        );
        assert!(
            rt.find("session-worktree-delete-root").is_none(),
            "root workspace must never expose a delete action"
        );
        assert!(rt.find("session-worktree-delete-feat-wt").is_some());
        click(&mut rt, rune_theme_codenomad::composer::WORKTREE_CREATE);
        assert!(is_open(&rt.state));
        assert!(rt.find(theme::CREATE_DIALOG).is_some());

        // "root" is invalid; confirm stays disabled.
        rt.update(|s, _| {
            s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("root");
        });
        settle(&mut rt);
        click(&mut rt, theme::CREATE_CONFIRM);
        assert!(
            !rt.state
                .shell
                .worktree_dialogs
                .create
                .as_ref()
                .unwrap()
                .submitting
        );

        // Valid slug submits and closes after HTTP response.
        rt.update(|s, _| {
            s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("wt-new");
        });
        settle(&mut rt);
        click(&mut rt, theme::CREATE_CONFIRM);

        let deadline = Instant::now() + Duration::from_secs(3);
        while is_open(&rt.state) {
            assert!(Instant::now() < deadline, "create dialog did not complete");
            rt.frame(1.0 / 60.0);
            thread::sleep(Duration::from_millis(5));
        }

        let requests = seen.lock().unwrap().clone();
        assert!(
            requests
                .iter()
                .any(|req| req.starts_with("POST /api/workspaces/")
                    && req.contains("\"slug\":\"wt-new\"")),
            "expected POST worktrees request, got {requests:?}"
        );
        assert_eq!(
            requests
                .iter()
                .filter(|req| req.starts_with("POST ")
                    && req.contains("/sessions/ses-1/worktree ")
                    && req.contains("\"worktreeSlug\":\"wt-new\""))
                .count(),
            1
        );
        assert_eq!(crate::git::placement(&rt.state), Some("wt-new"));
        assert!(!crate::git::placement_unconfirmed(&rt.state));
        assert_eq!(
            rt.state
                .transcript_display
                .messages
                .backend()
                .unwrap()
                .session_directory
                .as_deref(),
            Some("/repo/.codenomad/worktrees/wt-new")
        );
    }

    #[test]
    fn delete_worktree_shows_classified_dirty_error_and_copies_raw_and_sanitized() {
        let (base, seen, _handle) = mock_router(
            |line| {
                if line.starts_with("DELETE ") && line.contains("/worktrees/feat-wt") {
                    (
                        "409 Conflict",
                        r#"{"error":"D:\\CodeNomad\\wt contains modified or untracked files, use --force to delete it"}"#.into(),
                    )
                } else if line.contains("/worktrees") {
                    (
                        "200 OK",
                        r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"},{"slug":"feat-wt","branch":"feat-wt","directory":"/repo/.codenomad/worktrees/feat-wt"}]}"#.into(),
                    )
                } else {
                    ("200 OK", r#"{"sessions":[]}"#.into())
                }
            },
            16,
        );
        let s = ready_state_with_server(&base, sample_trees());
        let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        rt.on_key =
            Some(|s, event, tx| strings::with_locale("en", || crate::shell::keys(s, event, tx)));
        rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
        settle(&mut rt);

        // SH15: delete action lives inside the composer `Worktree:` selector menu, never in a sidebar footer.
        assert!(rt.find("worktree-sidebar-bar").is_none());
        click(&mut rt, rune_theme_codenomad::composer::WORKTREE_TRIGGER);
        assert!(
            rt.find(rune_theme_codenomad::composer::WORKTREE_MENU)
                .is_some()
        );
        click(&mut rt, "session-worktree-delete-feat-wt");
        assert!(rt.find(theme::DELETE_DIALOG).is_some());
        // Without `force-worktree-delete` capability, Force checkbox must stay hidden and unchecked,
        // and root MUST never be selected.
        assert!(rt.find(theme::DELETE_FORCE).is_none());
        let dlg = rt.state.shell.worktree_dialogs.delete.as_ref().unwrap();
        assert!(!dlg.can_force);
        assert!(!dlg.force);
        assert_eq!(dlg.selected_slug, "feat-wt");

        click(&mut rt, theme::DELETE_CONFIRM);
        let deadline = Instant::now() + Duration::from_secs(3);
        while rt
            .state
            .shell
            .worktree_dialogs
            .delete
            .as_ref()
            .and_then(|d| d.error.as_ref())
            .is_none()
        {
            assert!(Instant::now() < deadline, "delete error did not arrive");
            rt.frame(1.0 / 60.0);
            thread::sleep(Duration::from_millis(5));
        }
        settle(&mut rt);

        // Request must NOT include force=true when checkbox was unchecked.
        let reqs = seen.lock().unwrap().clone();
        assert!(
            reqs.iter()
                .any(|req| req.starts_with("DELETE /api/workspaces/") && !req.contains("force=")),
            "expected non-forced DELETE, got {reqs:?}"
        );

        // Classified cause & copy actions render cleanly.
        assert!(
            rt.find(theme::DELETE_COPY_RAW).is_some(),
            "missing DELETE_COPY_RAW; elements={:?}",
            rt.elements()
                .iter()
                .filter_map(|e| e.key.as_deref())
                .collect::<Vec<_>>()
        );
        assert!(rt.find(theme::DELETE_COPY_SANITIZED).is_some());
        click(&mut rt, theme::DELETE_COPY_RAW);
        assert!(
            clipboard
                .text()
                .unwrap_or_default()
                .contains("D:\\CodeNomad\\wt")
        );
        click(&mut rt, theme::DELETE_COPY_SANITIZED);
        assert!(clipboard.text().unwrap_or_default().contains("[path]"));
    }

    #[test]
    fn force_delete_must_be_confirmed_for_the_selected_checkout() {
        let replaced = Arc::new(AtomicBool::new(false));
        let switch = replaced.clone();
        let (base, seen, _handle) = mock_router(
            move |line| {
                if line.contains("/api/meta") {
                    return (
                        "200 OK",
                        r#"{"serverId":"force-fixture","apiContract":1,"capabilities":["force-worktree-delete"]}"#.into(),
                    );
                }
                if line.starts_with("DELETE ") {
                    return ("204 No Content", String::new());
                }
                if line.contains("/worktrees") {
                    let slug = if switch.load(Ordering::SeqCst) {
                        "new-wt"
                    } else {
                        "feat-wt"
                    };
                    return ("200 OK", serde_json::json!({
                        "gitAvailable":true, "isGitRepo":true, "worktrees":[
                            {"slug":"root","branch":"main","directory":"/repo"},
                            {"slug":slug,"branch":slug,"directory":format!("/repo/.codenomad/worktrees/{slug}")}
                        ]
                    }).to_string());
                }
                ("200 OK", r#"{"sessions":[]}"#.into())
            },
            16,
        );
        let s = ready_state_with_server(&base, sample_trees());
        let (backend, project, _) = active_scope(&s).unwrap();
        platform::block_on(backend.attest_server()).unwrap();
        let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
        rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
        settle(&mut rt);
        click(&mut rt, rune_theme_codenomad::composer::WORKTREE_TRIGGER);
        click(&mut rt, "session-worktree-delete-feat-wt");
        click(&mut rt, theme::DELETE_FORCE);
        assert!(
            rt.state
                .shell
                .worktree_dialogs
                .delete
                .as_ref()
                .unwrap()
                .force
        );

        replaced.store(true, Ordering::SeqCst);
        rt.update(move |s, _| on_worktrees_changed(s, &project.id));
        let deadline = Instant::now() + Duration::from_secs(3);
        while is_open(&rt.state) {
            assert!(
                Instant::now() < deadline,
                "confirmation stayed open after its target disappeared"
            );
            rt.frame(1.0 / 60.0);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            !seen
                .lock()
                .unwrap()
                .iter()
                .any(|req| req.starts_with("DELETE "))
        );
        rt.update(|s, tx| {
            assert!(open_delete(s, "new-wt".into(), None, tx));
            assert!(!s.shell.worktree_dialogs.delete.as_ref().unwrap().force);
        });
        settle(&mut rt);
        click(&mut rt, theme::DELETE_FORCE);
        click(&mut rt, theme::DELETE_CONFIRM);
        let deadline = Instant::now() + Duration::from_secs(3);
        while is_open(&rt.state) {
            assert!(Instant::now() < deadline, "forced deletion did not settle");
            rt.frame(1.0 / 60.0);
            thread::sleep(Duration::from_millis(5));
        }
        let requests = seen.lock().unwrap();
        let mut deletes = requests.iter().filter(|req| req.starts_with("DELETE "));
        assert!(
            deletes
                .next()
                .unwrap()
                .contains("/worktrees/new-wt?force=true ")
        );
        assert!(deletes.next().is_none());
    }

    #[test]
    fn worktrees_changed_event_during_open_conversation_refreshes_inventory_and_enables_delete() {
        let (base, _seen, _handle) = mock_router(
            |line| {
                if line.contains("/worktrees") {
                    (
                        "200 OK",
                        r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"},{"slug":"external-wt","branch":"external-wt","directory":"/repo/.codenomad/worktrees/external-wt"}]}"#.into(),
                    )
                } else {
                    ("200 OK", r#"{"sessions":[]}"#.into())
                }
            },
            8,
        );
        // Start with only root worktree -> Delete is initially disabled.
        let root_only = vec![Worktree {
            slug: "root".into(),
            label: Some("main".into()),
            directory: "/repo".into(),
            service_directory: None,
            branch: Some("main".into()),
            head: None,
            missing: false,
        }];
        let s = ready_state_with_server(&base, root_only);
        let ws_id = s
            .screen
            .launcher()
            .unwrap()
            .project
            .as_ref()
            .unwrap()
            .id
            .clone();
        assert!(!can_delete(&s));

        let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
        rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
        settle(&mut rt);

        // Simulate an open-conversation WorkspaceEvent::WorktreesChanged arriving through
        // `workspace::mission_event` (same call site as `chat/events.rs`).
        rt.update(move |s, _| {
            workspace::mission_event(
                s,
                Some(&WorkspaceEvent::WorktreesChanged {
                    workspace_id: ws_id.clone(),
                }),
            );
        });

        let deadline = Instant::now() + Duration::from_secs(3);
        while !can_delete(&rt.state) {
            assert!(
                Instant::now() < deadline,
                "WorktreesChanged during open conversation did not refresh inventory"
            );
            rt.frame(1.0 / 60.0);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(can_delete(&rt.state));
    }

    #[test]
    fn worktrees_changed_uses_cached_read_and_skips_fencing_when_git_matches() {
        let changed = Arc::new(AtomicBool::new(false));
        let changed_srv = changed.clone();
        let (base, seen, _handle) = mock_router(
            move |line| {
                if line.contains("/worktrees") {
                    let body = if changed_srv.load(Ordering::SeqCst) {
                        r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"},{"slug":"wt2","branch":"wt2","directory":"/repo/.codenomad/worktrees/wt2"}]}"#
                    } else {
                        r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"}]}"#
                    };
                    ("200 OK", body.into())
                } else {
                    ("200 OK", r#"{"sessions":[]}"#.into())
                }
            },
            12,
        );
        let root_only = vec![Worktree {
            slug: "root".into(),
            label: None,
            directory: "/repo".into(),
            service_directory: None,
            branch: Some("main".into()),
            head: None,
            missing: false,
        }];
        let mut s = ready_state_with_server(&base, root_only);
        let ws_id = s
            .screen
            .launcher()
            .unwrap()
            .project
            .as_ref()
            .unwrap()
            .id
            .clone();
        s.git
            .owner
            .as_mut()
            .unwrap()
            .clear_worktrees_dirty_for_test();

        let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
        rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
        settle(&mut rt);
        seen.lock().unwrap().clear();

        // 1. Identical inventory: cached GET /worktrees (no ?fresh=true) and no redundant git::Ui fence.
        let ws_id_first = ws_id.clone();
        rt.update(move |s, _| on_worktrees_changed(s, &ws_id_first));
        let deadline = Instant::now() + Duration::from_secs(3);
        while rt.state.shell.worktree_dialogs.inventory_read.is_some() {
            assert!(Instant::now() < deadline, "inventory read did not finish");
            rt.frame(1.0 / 60.0);
            thread::sleep(Duration::from_millis(5));
        }

        {
            let requests = seen.lock().unwrap();
            let wt_reqs: Vec<&String> = requests
                .iter()
                .filter(|r| r.contains("/worktrees"))
                .collect();
            assert_eq!(wt_reqs.len(), 1);
            assert!(
                !wt_reqs[0].contains("fresh=true"),
                "on_worktrees_changed must use cached GET /worktrees: {:?}",
                wt_reqs
            );
        }
        assert!(
            !rt.state
                .git
                .owner
                .as_ref()
                .unwrap()
                .worktrees_dirty_for_test(),
            "identical inventory must not fence or re-dirty git::Ui"
        );

        // 2. Changed inventory: fences git::Ui with cached mode (dirty=true, fresh=false).
        changed.store(true, Ordering::SeqCst);
        rt.update(move |s, _| on_worktrees_changed(s, &ws_id));
        let deadline = Instant::now() + Duration::from_secs(3);
        while rt.state.shell.worktree_dialogs.inventory_read.is_some() {
            assert!(
                Instant::now() < deadline,
                "second inventory read did not finish"
            );
            rt.frame(1.0 / 60.0);
            thread::sleep(Duration::from_millis(5));
        }
        let owner = rt.state.git.owner.as_ref().unwrap();
        assert!(
            owner.worktrees_dirty_for_test(),
            "changed inventory must dirty git::Ui"
        );
        assert!(
            !owner.worktrees_fresh_for_test(),
            "fencing after a fresh server inventory must keep git::Ui on cached mode"
        );
    }

    #[test]
    fn inventory_retry_backs_off_exponentially_and_caps_passive_retries() {
        // Exponential backoff: 5s -> 10s -> 20s -> 40s -> 80s -> 160s -> 300s (capped).
        assert_eq!(Host::inventory_retry_delay(0), Duration::from_secs(5));
        assert_eq!(Host::inventory_retry_delay(1), Duration::from_secs(10));
        assert_eq!(Host::inventory_retry_delay(2), Duration::from_secs(20));
        assert_eq!(Host::inventory_retry_delay(3), Duration::from_secs(40));
        assert_eq!(Host::inventory_retry_delay(4), Duration::from_secs(80));
        assert_eq!(Host::inventory_retry_delay(5), Duration::from_secs(160));
        assert_eq!(Host::inventory_retry_delay(6), Duration::from_secs(300));
        assert_eq!(Host::inventory_retry_delay(10), Duration::from_secs(300));

        // Passive background retries stop after PASSIVE_INVENTORY_RETRY_CAP consecutive failures.
        let mut host = Host::default();
        for expected in 1..PASSIVE_INVENTORY_RETRY_CAP {
            host.schedule_inventory_retry();
            assert_eq!(host.inventory_retry_failures, expected);
            assert!(
                host.inventory_retry_at.is_some(),
                "failure {expected} should still schedule a passive retry"
            );
        }
        host.schedule_inventory_retry();
        assert_eq!(host.inventory_retry_failures, PASSIVE_INVENTORY_RETRY_CAP);
        assert!(
            host.inventory_retry_at.is_none(),
            "passive retries must stop at the failure cap when no dialog is open"
        );

        // Scope reset clears the failure counter.
        host.reset_scope(None);
        assert_eq!(host.inventory_retry_failures, 0);
        assert!(host.inventory_retry_at.is_none());

        // Real poll loop: Ok(Ok(_)) resets failures; passive failures stop at cap;
        // worktrees-changed event resets failures again.
        let (base, _seen, _handle) = mock_router(|_| ("500 Internal Server Error", "{}".into()), 8);
        let mut s = ready_state_with_server(&base, sample_trees());
        let (backend, project, _) = active_scope(&s).unwrap();
        let mut tx = Tx::default();
        poll(&mut s, &mut tx);
        s.shell.worktree_dialogs.inventory_read = None;

        for expected in 1..=PASSIVE_INVENTORY_RETRY_CAP {
            let (tx_res, rx_res) = bounded(1);
            tx_res.try_send(Err(false)).unwrap();
            s.shell.worktree_dialogs.inventory_read = Some((backend.clone(), rx_res));
            poll(&mut s, &mut tx);
            assert_eq!(s.shell.worktree_dialogs.inventory_retry_failures, expected);
            if expected < PASSIVE_INVENTORY_RETRY_CAP {
                assert!(s.shell.worktree_dialogs.inventory_retry_at.is_some());
            } else {
                assert!(s.shell.worktree_dialogs.inventory_retry_at.is_none());
            }
        }

        // Worktrees-changed resets backoff and starts a fresh read.
        on_worktrees_changed(&mut s, &project.id);
        assert_eq!(s.shell.worktree_dialogs.inventory_retry_failures, 0);
        assert!(s.shell.worktree_dialogs.inventory_retry_at.is_none());

        // Ok(Ok(_)) resets backoff counter.
        s.shell.worktree_dialogs.inventory_retry_failures = 3;
        let (tx_ok, rx_ok) = bounded(1);
        tx_ok
            .try_send(Ok(Worktrees {
                repository: Repository::Git,
                trees: sample_trees(),
                default_directory: None,
                non_removable: Default::default(),
            }))
            .unwrap();
        s.shell.worktree_dialogs.inventory_read = Some((backend, rx_ok));
        poll(&mut s, &mut tx);
        assert_eq!(s.shell.worktree_dialogs.inventory_retry_failures, 0);
        assert!(s.shell.worktree_dialogs.inventory_retry_at.is_none());
    }

    #[test]
    fn create_worktree_while_agent_running_does_not_move_session() {
        let (base, seen, _handle) = mock_router(
            |line| {
                if line.starts_with("POST ") && line.contains("/worktrees ") {
                    (
                        "201 Created",
                        r#"{"slug":"wt-busy","directory":"/repo/.codenomad/worktrees/wt-busy","branch":"wt-busy"}"#.into(),
                    )
                } else if line.contains("/worktrees") {
                    (
                        "200 OK",
                        r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"},{"slug":"wt-busy","branch":"wt-busy","directory":"/repo/.codenomad/worktrees/wt-busy"}]}"#.into(),
                    )
                } else {
                    ("200 OK", r#"{"sessions":[]}"#.into())
                }
            },
            16,
        );
        let mut s = ready_state_with_server(&base, sample_trees());
        s.agent.as_mut().unwrap().running = true;
        let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
        rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
        settle(&mut rt);

        rt.update(|s, tx| {
            assert!(open_create(s, None, tx));
            s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("wt-busy");
            submit_create(s, tx);
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while is_open(&rt.state) {
            assert!(Instant::now() < deadline, "create dialog did not settle");
            rt.frame(1.0 / 60.0);
            thread::sleep(Duration::from_millis(5));
        }
        let requests = seen.lock().unwrap().clone();
        assert!(
            requests
                .iter()
                .any(|req| req.starts_with("POST /api/workspaces/") && req.contains("/worktrees ")),
            "expected POST worktrees, got {requests:?}"
        );
        assert!(
            !requests
                .iter()
                .any(|req| req.contains("/sessions/") && req.contains("/worktree ")),
            "must not bypass can_place() and move a running session: {requests:?}"
        );
    }

    #[test]
    fn review_window_rebound_family_stays_blocked_through_move_and_reconciliation() {
        use crate::files::test_http::{Http, Request, wait};

        async fn serve_until(http: &Http, moved: &std::cell::Cell<bool>, route: &str) -> Request {
            loop {
                let request = http.accept().await;
                let line = request.header.lines().next().unwrap();
                if line.contains(route) {
                    return request;
                }
                let body = creation_reply(line, moved);
                let status = if line.starts_with("POST ") && line.contains("/worktrees ") {
                    201
                } else {
                    200
                };
                let _ = request.try_reply(status, body).await;
            }
        }

        crate::platform::block_on(async {
            let http = Http::new().await;
            let moved = std::cell::Cell::new(false);
            let mut s = ready_state_with_server(&http.backend.base, sample_trees());
            let mut tx = Tx::default();
            assert!(open_create(&mut s, None, &mut tx));
            s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("wt-new");
            let (done, reply) = bounded(1);
            let wake = std::mem::replace(
                &mut s.wake,
                Arc::new(move || {
                    let _ = done.try_send(());
                }),
            );
            submit_create(&mut s, &mut tx);
            s.wake = wake;
            let post = wait(serve_until(&http, &moved, "/sessions/ses-1/worktree ")).await;
            let receipt = creation_reply(&post.header, &moved);
            let (events, incoming) = bounded(1);
            s.incoming = Some(incoming);
            events
                .try_send(crate::transport::Event::Workspace(
                    WorkspaceEvent::SessionMoved {
                        workspace_id: "header-windows".into(),
                        session_id: "ses-1".into(),
                    },
                ))
                .unwrap();
            assert!(crate::chat::events::poll_chat(&mut s, 1));
            launcher::poll(&mut s, &mut tx);
            let rebind = wait(serve_until(&http, &moved, "/instance/api/session/ses-1 ")).await;
            let bound = creation_reply(&rebind.header, &moved);
            rebind.reply(200, bound).await;
            wait(async {
                while s.screen.launcher().unwrap().pending {
                    launcher::poll(&mut s, &mut tx);
                    crate::platform::sleep(Duration::from_millis(5)).await;
                }
            })
            .await;
            assert_eq!(crate::git::placement(&s), Some("wt-new"));
            poll(&mut s, &mut tx);
            // The new reader and agent are ready before the move POST answers.
            s.phase = crate::Phase::Ready;
            s.reader = None;
            if let Some(agent) = &mut s.agent {
                agent.fixture_ready();
            }
            let (commands, _sent) = bounded(1);
            s.commands = Some(commands);
            s.incoming = None;
            s.draft = TextEdit::new("Follow-up");
            let blocked_during_post = !crate::composer::can_send(&s);
            post.reply(200, receipt).await;
            let inventory = wait(serve_until(
                &http,
                &moved,
                "/instance/api/session?project=proj-1",
            ))
            .await;
            poll(&mut s, &mut tx);
            let blocked_during_reconciliation = !crate::composer::can_send(&s);
            let mut child = s.transcript_display.messages.backend().unwrap().clone();
            child.session = "ses-child".into();
            workspace::bound(&mut s, &child);
            crate::git::connected_placed(&mut s, &child, "wt-new");
            s.draft = TextEdit::new("Follow-up in child");
            let child_blocked = !crate::composer::can_send(&s);
            let family = creation_reply(&inventory.header, &moved);
            inventory.reply(200, family).await;
            let placement = wait(serve_until(&http, &moved, "/instance/api/session/ses-1 ")).await;
            let bound = creation_reply(&placement.header, &moved);
            placement.reply(200, bound).await;
            let activity = wait(serve_until(&http, &moved, "/session/active?")).await;
            activity.reply(200, serde_json::json!({"data":{}})).await;
            wait(reply.recv()).await.unwrap();
            poll(&mut s, &mut tx);
            assert!(
                crate::composer::can_send(&s),
                "verified move must release the composer"
            );
            assert!(
                blocked_during_post,
                "rebind admitted a prompt before the move POST answered"
            );
            assert!(
                blocked_during_reconciliation,
                "rebind admitted a prompt during reconciliation"
            );
            assert!(
                child_blocked,
                "a child accepted a prompt during reconciliation"
            );
        });
    }

    #[test]
    fn convergence_placement_child_only_in_post() {
        check_extended_move("ses-receipt", false, false);
    }

    #[test]
    fn convergence_placement_child_only_in_reconciliation() {
        check_extended_move("ses-late", false, false);
    }

    #[test]
    fn convergence_placement_shared_by_attested_profiles() {
        check_extended_move("ses-child", true, false);
    }

    #[test]
    fn final_window_revoked_before_placement_hold_recovers_only_on_original_server() {
        check_extended_move("ses-child", true, true);
    }

    #[test]
    fn final_window_ordinary_move_keeps_origin_across_revocation_and_owner_switch() {
        ordinary_move_across_outage(false);
    }

    #[test]
    fn final_window_ordinary_move_after_stream_drop_cannot_escape_its_hold() {
        ordinary_move_across_outage(true);
    }

    fn ordinary_move_across_outage(drop_first: bool) {
        let (sent, posted) = std::sync::mpsc::channel();
        let moved = std::cell::Cell::new(false);
        let deny = Arc::new(AtomicBool::new(false));
        let revoked = deny.clone();
        let (base, _, _guard) = mock_router(
            move |line| {
                if line.contains("/api/meta") {
                    if revoked.load(Ordering::SeqCst) {
                        return ("401 Unauthorized", "{}".into());
                    }
                    return (
                        "200 OK",
                        r#"{"serverId":"server-a","apiContract":1}"#.into(),
                    );
                }
                if line.contains("/sessions/ses-1/worktree ") {
                    sent.send(()).unwrap();
                    return ("200 OK", "{".into());
                }
                if line.contains("/api/events") {
                    return ("200 OK", ": connected\n\n".into());
                }
                ("200 OK", creation_reply(line, &moved).to_string())
            },
            12,
        );
        let mut trees = sample_trees();
        trees[1].slug = "wt-new".into();
        let mut s = ready_state_with_server(&base, trees);
        let (original, _, _) = active_scope(&s).unwrap();
        platform::block_on(original.attest_server()).unwrap();
        if drop_first {
            platform::block_on(async {
                let (out, events) = bounded(8);
                codenomad_client::stream::start(original.clone(), 1, out, Default::default());
                crate::files::test_http::wait(async {
                    while !matches!(
                        events.recv().await.unwrap(),
                        codenomad_client::recovery::Input::Closed(1)
                    ) {}
                })
                .await;
            });
            assert!(original.client.has_unattested_stream_drop());
            assert!(original.client.attestation_revoked());
            assert_eq!(original.client.server_identity(), Some("server-a"));
        }
        launcher::place(&mut s, "wt-new".into());
        if drop_first && !s.screen.launcher().unwrap().pending {
            assert!(posted.try_recv().is_err());
            return;
        }
        posted.recv_timeout(Duration::from_secs(5)).unwrap();
        deny.store(true, Ordering::SeqCst);
        assert!(platform::block_on(original.attest_server()).is_err());
        assert!(original.client.attestation_revoked());
        let mut other = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        other.workspace = original.workspace.clone();
        other.session = original.session.clone();
        crate::git::connected(&mut s, &other);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut tx = Tx::default();
        while s.screen.launcher().unwrap().pending {
            assert!(Instant::now() < deadline);
            launcher::poll(&mut s, &mut tx);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!crate::git::placement_unconfirmed(&s));
        crate::git::connected(&mut s, &original);
        let protected_before_reattestation = crate::git::placement_unconfirmed(&s);
        deny.store(false, Ordering::SeqCst);
        platform::block_on(original.attest_server()).unwrap();
        crate::git::connected(&mut s, &original);
        let hold =
            crate::git::placement_hold(&s).expect("reattestation lost the ordinary move hold");
        assert!(!hold.answered && hold.members.contains("ses-child"));
        assert!(
            protected_before_reattestation,
            "ordinary move unprotected during outage"
        );
    }

    fn check_extended_move(child: &str, alias: bool, revoke_before_hold: bool) {
        use serde_json::json;
        let (entered, waiting) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let revoke = Arc::new(AtomicBool::new(false));
        let revoked = revoke.clone();
        let moved = std::cell::Cell::new(false);
        let at_receipt = child == "ses-receipt";
        let (base, _, _guard) = mock_router(
            move |line| {
                let mut body = creation_reply(line, &moved);
                let inventory =
                    line.contains("/instance/api/session?project=proj-1") && moved.get();
                let activity = line.contains("/session/active?") && moved.get();
                if line.contains("/api/meta") {
                    if revoked.load(Ordering::SeqCst) {
                        return ("401 Unauthorized", "{}".into());
                    }
                    body = json!({"serverId":"server-a","apiContract":1,"capabilities":[]});
                } else if line.contains("/sessions/ses-1/worktree ") {
                    body["sessionIds"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!("ses-receipt"));
                } else if inventory {
                    body["data"].as_array_mut().unwrap().push(json!({
                        "id":"ses-late","parentID":"ses-1",
                        "location":{"directory":"/repo/.codenomad/worktrees/wt-new"}
                    }));
                }
                if (at_receipt && inventory) || (!at_receipt && activity) {
                    entered.send(()).unwrap();
                    let _ = resume.recv_timeout(Duration::from_secs(5));
                }
                if activity {
                    return ("503 Unavailable", "{}".into());
                }
                let status = if line.starts_with("POST ") && line.contains("/worktrees ") {
                    "201 Created"
                } else {
                    "200 OK"
                };
                (status, body.to_string())
            },
            16,
        );
        let mut s = ready_state_with_server(&base, sample_trees());
        let (mut original, _, _) = active_scope(&s).unwrap();
        original.session = child.into();
        let profile = |id: &'static str| {
            let attested = std::cell::Cell::new(false);
            let (base, _, guard) = mock_router(
                move |line| {
                    if line.contains("/api/meta") && attested.replace(true) {
                        attested.set(false);
                        return ("401 Unauthorized", "{}".into());
                    }
                    (
                        "200 OK",
                        json!({"serverId":id,"apiContract":1,"capabilities":[]}).to_string(),
                    )
                },
                1,
            );
            let mut backend = Backend::unauthenticated(&base).unwrap();
            backend.workspace = "another-occurrence".into();
            backend.session = child.into();
            assert_eq!(platform::block_on(backend.attest_server()).unwrap(), id);
            (backend, guard)
        };
        let profiles = alias.then(|| {
            assert_eq!(
                platform::block_on(original.attest_server()).unwrap(),
                "server-a"
            );
            (profile("server-a"), profile("server-b"))
        });
        let mut tx = Tx::default();
        assert!(open_create(&mut s, None, &mut tx));
        s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("wt-new");
        let (done, reply) = std::sync::mpsc::channel();
        let wake = std::mem::replace(
            &mut s.wake,
            Arc::new(move || {
                let _ = done.send(());
            }),
        );
        submit_create(&mut s, &mut tx);
        s.wake = wake;
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        s.renew_scope();
        poll(&mut s, &mut tx);
        let blocked = |s: &mut State| {
            if let Some(((same, _), (other, _))) = &profiles {
                crate::git::connected(s, other);
                assert!(
                    !crate::git::placement_unconfirmed(s),
                    "unrelated server blocked"
                );
                crate::git::connected(s, same);
            } else {
                crate::git::connected(s, &original);
            }
            crate::git::placement_unconfirmed(s)
        };
        let during = blocked(&mut s);
        release.send(()).unwrap();
        reply.recv_timeout(Duration::from_secs(5)).unwrap();
        if revoke_before_hold {
            revoke.store(true, Ordering::SeqCst);
            assert!(platform::block_on(original.attest_server()).is_err());
            assert!(original.client.attestation_revoked());
            crate::git::connected(&mut s, &original);
        }
        let in_flight = crate::git::placement_unconfirmed(&s);
        poll(&mut s, &mut tx);
        if revoke_before_hold {
            let deposited = crate::git::placement_unconfirmed(&s);
            revoke.store(false, Ordering::SeqCst);
            assert_eq!(
                platform::block_on(original.attest_server()).unwrap(),
                "server-a"
            );
            let (_, (other, _)) = profiles.as_ref().unwrap();
            crate::git::connected(&mut s, other);
            assert!(!crate::git::placement_unconfirmed(&s));
            crate::git::connected(&mut s, &original);
            assert!(
                crate::git::placement_hold(&s).is_some_and(|hold| {
                    hold.answered && hold.members.contains("ses-1") && hold.members.contains(child)
                }),
                "reattestation lost the original family hold"
            );
            assert_eq!(
                (in_flight, deposited),
                (true, true),
                "original connection during outage: in flight, then deposited"
            );
        }
        let after = blocked(&mut s);
        assert_eq!(
            (during, after),
            (true, true),
            "{child}: in flight, then failed activity read"
        );
        let hold = crate::git::placement_hold(&s).unwrap();
        assert!(hold.answered);
        if let Some(((same, _), (other, _))) = &profiles {
            assert!(platform::block_on(same.attest_server()).is_err());
            assert!(same.client.attestation_revoked());
            assert!(crate::git::placement_hold(&s).is_none());
            crate::git::release_placement(&mut s, &same.base, &hold);
            assert_eq!(
                platform::block_on(same.attest_server()).unwrap(),
                "server-a"
            );
            assert!(crate::git::placement_hold(&s).is_some());
            let mut independent = original.clone();
            independent.session = "ses-independent".into();
            s.git.hold_placement_for(
                launcher::placement::server(&independent),
                crate::git::PlacementHold {
                    members: HashSet::from([independent.session.clone()]),
                    answered: true,
                },
            );
            s.git
                .hold_placement_for(launcher::placement::server(other), hold.clone());
            crate::git::release_placement(&mut s, &same.base, &hold);
            for backend in [same, &original] {
                crate::git::connected(&mut s, backend);
                assert!(!crate::git::placement_unconfirmed(&s));
            }
            for backend in [other, &independent] {
                crate::git::connected(&mut s, backend);
                assert!(crate::git::placement_unconfirmed(&s));
            }
        }
    }

    #[test]
    fn projects_create_uncertain_move_holds_session() {
        check_uncertain_move(false);
    }

    #[test]
    fn projects_session_moved_before_reply_keeps_original_family_hold() {
        check_uncertain_move(true);
    }

    fn check_uncertain_move(rebind: bool) {
        let (entered, moving) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let moved = std::cell::Cell::new(false);
        let (base, seen, _guard) = mock_router(
            move |line| {
                if line.starts_with("POST ") && line.contains("/worktrees ") {
                    (
                        "201 Created",
                        r#"{"slug":"wt-new","directory":"/repo/wt-new"}"#.into(),
                    )
                } else if line.starts_with("POST ") && line.contains("/worktree ") {
                    if rebind {
                        moved.set(true);
                        entered.send(()).unwrap();
                        let _ = resume.recv_timeout(Duration::from_secs(5));
                    }
                    // The move reached the server, but its acknowledgement was truncated.
                    ("200 OK", "{".into())
                } else if line.contains("/instance/api/location?") {
                    (
                        "200 OK",
                        r#"{"data":{"directory":"/repo","project":{"id":"proj-1"}}}"#.into(),
                    )
                } else if line.contains("/instance/api/session/ses-1 ") && moved.get() {
                    ("200 OK", r#"{"data":{"id":"ses-1","title":"Moved","location":{"directory":"/repo/wt-new"},"listWorktreeSlug":"wt-new"}}"#.into())
                } else if line.contains("/instance/api/session/ses-1 ") {
                    ("200 OK", r#"{"data":{"id":"ses-1","title":"Root","location":{"directory":"/repo"},"listWorktreeSlug":"root"}}"#.into())
                } else if line.contains("/instance/api/session?project=proj-1") {
                    ("200 OK", r#"{"data":[{"id":"ses-1","location":{"directory":"/repo"}},{"id":"ses-unrelated","location":{"directory":"/repo"}}],"cursor":{"next":"next-page"}}"#.into())
                } else if line.contains("/instance/api/session?cursor=next-page") {
                    ("200 OK", r#"{"data":[{"id":"ses-unseen","parentID":"ses-1","location":{"directory":"/repo"}}],"cursor":{}}"#.into())
                } else if line.contains("/worktrees") {
                    ("200 OK", r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","directory":"/repo"},{"slug":"wt-new","directory":"/repo/wt-new"}]}"#.into())
                } else {
                    ("200 OK", "{}".into())
                }
            },
            16,
        );
        let mut s = ready_state_with_server(&base, sample_trees());
        let mut tx = Tx::default();
        assert!(crate::git::can_place(&s));
        assert!(open_create(&mut s, None, &mut tx));
        s.shell.worktree_dialogs.create.as_mut().unwrap().input = TextEdit::new("wt-new");
        let (done, reply) = std::sync::mpsc::channel();
        let wake = std::mem::replace(
            &mut s.wake,
            Arc::new(move || {
                let _ = done.send(());
            }),
        );
        submit_create(&mut s, &mut tx);
        s.wake = wake;
        let deadline = Instant::now() + Duration::from_secs(5);
        if rebind {
            moving.recv_timeout(Duration::from_secs(5)).unwrap();
            let original = s.screen.launcher().unwrap().connection.clone().unwrap();
            let scope = s.input_scope.clone();
            let (events, incoming) = bounded(1);
            s.incoming = Some(incoming);
            events
                .try_send(crate::transport::Event::Workspace(
                    WorkspaceEvent::SessionMoved {
                        workspace_id: original.workspace.clone(),
                        session_id: original.session.clone(),
                    },
                ))
                .unwrap();
            assert!(crate::chat::events::poll_chat(&mut s, 1));
            assert_eq!(
                s.screen.launcher().unwrap().rebind_after_send.as_deref(),
                Some("ses-1")
            );
            launcher::poll(&mut s, &mut tx);
            assert!(s.screen.launcher().unwrap().pending);
            release.send(()).unwrap();
            while s.screen.launcher().unwrap().pending {
                assert!(Instant::now() < deadline, "rebind did not settle");
                launcher::poll(&mut s, &mut tx);
                thread::sleep(Duration::from_millis(5));
            }
            assert!(!s.current_scope(&scope));
            assert_eq!(crate::git::placement(&s), Some("wt-new"));
            // The launcher has rebound before the dialog consumes the move receipt.
            reply.recv_timeout(Duration::from_secs(5)).unwrap();
            let mut other = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
            other.workspace = original.workspace.clone();
            other.session = original.session.clone();
            s.screen.launcher_mut().unwrap().connection = Some(other.clone());
            crate::git::connected(&mut s, &other);
            poll(&mut s, &mut tx);
            assert!(
                !crate::git::placement_unconfirmed(&s),
                "hold leaked to another backend"
            );
            s.screen.launcher_mut().unwrap().connection = Some(original.clone());
            crate::git::connected_placed(&mut s, &original, "wt-new");
        }
        while s
            .shell
            .worktree_dialogs
            .create
            .as_ref()
            .is_some_and(|d| d.submitting)
        {
            assert!(
                Instant::now() < deadline,
                "worktree creation did not settle"
            );
            poll(&mut s, &mut tx);
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            seen.lock()
                .unwrap()
                .iter()
                .any(|r| r.starts_with("POST ") && r.contains("/sessions/ses-1/worktree "))
        );
        assert!(crate::git::placement_unconfirmed(&s));
        let hold = crate::git::placement_hold(&s).unwrap();
        assert!(!hold.answered);
        assert_eq!(
            hold.members,
            std::collections::HashSet::from(["ses-1".to_owned(), "ses-unseen".to_owned()])
        );
        let requests = seen.lock().unwrap();
        let mut moves = requests.iter().enumerate().filter(|(_, req)| {
            req.starts_with("POST ") && req.contains("/sessions/ses-1/worktree ")
        });
        let (first_move, _) = moves.next().unwrap();
        assert!(moves.next().is_none(), "must not replay an uncertain move");
        assert!(
            requests[..first_move]
                .iter()
                .any(|req| req.contains("/instance/api/session?cursor=next-page")),
            "the family inventory must complete before placement"
        );
    }

    #[test]
    fn vanished_delete_target_preserves_error_card_for_reading_and_copying() {
        let (base, _seen, _handle) = mock_router(
            |line| {
                if line.starts_with("DELETE ") && line.contains("/worktrees/feat-wt") {
                    ("404 Not Found", r#"{"error":"Worktree not found"}"#.into())
                } else if line.contains("/worktrees") {
                    (
                        "200 OK",
                        r#"{"gitAvailable":true,"isGitRepo":true,"worktrees":[{"slug":"root","branch":"main","directory":"/repo"}]}"#.into(),
                    )
                } else {
                    ("200 OK", r#"{"sessions":[]}"#.into())
                }
            },
            16,
        );
        let s = ready_state_with_server(&base, sample_trees());
        let mut rt = Runtime::new(s, english, (1400.0, 900.0), Env::new(true, 1.0));
        rt.poll = Some(|s, _now, tx| crate::shell::poll(s, tx));
        settle(&mut rt);

        rt.update(|s, tx| {
            assert!(open_delete(s, "feat-wt".into(), None, tx));
            confirm_delete(s, "feat-wt", tx);
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        while rt
            .state
            .shell
            .worktree_dialogs
            .delete
            .as_ref()
            .is_some_and(|d| d.submitting || d.error.is_none())
        {
            assert!(Instant::now() < deadline, "delete error did not settle");
            rt.frame(1.0 / 60.0);
            thread::sleep(Duration::from_millis(5));
        }
        // Wait deterministically for the post-error inventory refresh (which drops `feat-wt`)
        // to mark `target_gone` while keeping the dialog and error card open.
        let refresh_deadline = Instant::now() + Duration::from_secs(3);
        while !rt
            .state
            .shell
            .worktree_dialogs
            .inventory
            .as_ref()
            .is_some_and(|inv| !inv.trees.iter().any(|t| t.slug == "feat-wt"))
            || !rt
                .state
                .shell
                .worktree_dialogs
                .delete
                .as_ref()
                .is_some_and(|d| d.target_gone)
        {
            assert!(
                Instant::now() < refresh_deadline,
                "post-error inventory refresh did not mark vanished delete target as target_gone"
            );
            rt.frame(1.0 / 60.0);
            thread::sleep(Duration::from_millis(5));
        }
        let dialog = rt
            .state
            .shell
            .worktree_dialogs
            .delete
            .as_ref()
            .expect("delete dialog must remain open so user can read/copy the error");
        assert!(dialog.error.is_some());
        assert!(dialog.target_gone);
    }
}
