use super::{DiffPreferences, Mode, Ui};
use crate::State;
use codenomad_client::{backend::Backend, transport::WorkspaceEvent};
use rune_theme_codenomad::git_diff::DiffState;
use std::{cell::Cell, rc::Rc};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};
type PlacementHolds = HashMap<(super::PlacementServer, String), Rc<PlacementHold>>;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct PlacementHold {
    pub members: HashSet<String>,
    pub answered: bool,
}

pub(crate) struct Binding {
    pub(super) hooks: &'static super::ShellHooks,
    pub owner: Option<Ui>,
    pub(super) detached_diff: DiffState,
    preferences: Rc<Cell<DiffPreferences>>,
    placement_unconfirmed: Rc<RefCell<PlacementHolds>>,
    preview_closed_by_event: bool,
    #[cfg(target_arch = "wasm32")]
    syntax_generation: u64,
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    pub scene: bool,
}

impl Binding {
    pub(crate) fn new(hooks: &'static super::ShellHooks) -> Self {
        Self {
            hooks,
            owner: None,
            detached_diff: DiffState::new(vec![]),
            preferences: Rc::new(Cell::new(DiffPreferences::default())),
            placement_unconfirmed: Default::default(),
            preview_closed_by_event: false,
            #[cfg(target_arch = "wasm32")]
            syntax_generation: 0,
            #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
            scene: false,
        }
    }

    pub(crate) fn retained_bytes(&self) -> usize {
        self.owner.as_ref().map_or(0, Ui::retained_bytes)
    }

    pub(crate) fn draft_bytes(&self) -> usize {
        self.owner.as_ref().map_or(0, Ui::draft_bytes)
    }

    pub(crate) fn evict_inactive_caches(&mut self) -> usize {
        self.owner.as_mut().map_or(0, Ui::evict_inactive_caches)
    }

    pub(crate) fn take(binding: &mut Box<Self>) -> Box<Self> {
        let fresh = Box::new(Self {
            preferences: binding.preferences.clone(),
            placement_unconfirmed: binding.placement_unconfirmed.clone(),
            ..Self::new(binding.hooks)
        });
        std::mem::replace(binding, fresh)
    }
}

pub(crate) fn diff_preferences(s: &State) -> DiffPreferences {
    s.git.preferences.get()
}

pub(crate) fn panel_overlay_open(s: &State) -> bool {
    s.git.owner.as_ref().is_some_and(|ui| {
        let picker_visible = ui.picker
            && ui.online
            && ui
                .inventory
                .as_ref()
                .is_some_and(|list| list.trees.iter().any(|tree| !tree.missing));
        let menu_visible = ui.open_menu.is_some() && ui.online;
        let discard_visible = ui.pending_discard.is_some() && ui.online && ui.mode == Mode::Changes;
        ui.shown && (menu_visible || picker_visible || discard_visible)
    })
}

pub(crate) fn overlay_open(s: &State) -> bool {
    placement_picker_open(s) || panel_overlay_open(s)
}

pub(crate) fn dismiss_placement_picker(s: &mut State) -> bool {
    s.git
        .owner
        .as_mut()
        .is_some_and(|ui| ui.placement_picker.take().is_some())
}

pub(crate) fn dismiss_panel_overlays(s: &mut State, tx: &mut rune::Tx) {
    super::menu::clear(s, tx);
    if let Some(ui) = &mut s.git.owner {
        ui.picker = false;
        ui.pending_discard = None;
    }
}

pub(crate) enum SessionDirectory {
    Root,
    ResolveSession(String),
}

pub(crate) fn session_directory(s: &State) -> SessionDirectory {
    if s.screen.is_launcher() {
        return SessionDirectory::Root;
    }
    let active = s
        .workspace
        .as_ref()
        .and_then(|ui| ui.active_session())
        .map(str::to_owned)
        .or_else(|| {
            s.git
                .owner
                .as_ref()
                .filter(|owner| !owner.backend.session.is_empty())
                .map(|owner| owner.backend.session.clone())
        });
    active.map_or(SessionDirectory::Root, SessionDirectory::ResolveSession)
}

pub(crate) fn is_composing(s: &State) -> bool {
    s.git
        .owner
        .as_ref()
        .is_some_and(|ui| ui.changes.draft.is_composing() || ui.filter.is_composing())
}

pub(crate) fn set_diff_preferences(s: &mut State, preference: DiffPreferences) {
    s.git.preferences.set(preference);
    if let Some(owner) = &mut s.git.owner {
        apply_preference(owner, preference);
    }
}

fn apply_preference(owner: &mut Ui, preference: DiffPreferences) -> bool {
    owner.reader.apply(
        preference,
        owner.preview.as_ref().map(|target| target.path.as_str()),
        owner.hide_whitespace,
    )
}

pub(crate) fn connected(s: &mut State, backend: &Backend) {
    connect(s, backend, None);
}

pub(crate) fn connected_placed(s: &mut State, backend: &Backend, slug: &str) {
    connect(s, backend, Some(slug));
}

pub(crate) fn defer_panel_reads(s: &mut State) {
    let deferred = (s.workspace_hooks.panel_reads_deferred)(s);
    if let Some(owner) = &mut s.git.owner {
        owner.panel_reads_deferred = deferred;
    }
}

fn connect(s: &mut State, backend: &Backend, placement: Option<&str>) {
    if s.git.owner.as_mut().is_some_and(|owner| match placement {
        Some(slug) => owner.bind_placed(backend, Some(slug)),
        None => owner.bind(backend),
    }) {
        sync_files(s);
        return;
    }
    let root = s
        .files
        .as_ref()
        .map(|files| files.tree.directory().into())
        .or_else(|| {
            s.screen
                .launcher()?
                .project
                .as_ref()
                .filter(|project| project.id == backend.workspace)
                .map(|project| project.path.clone())
        });
    let mut owner = Ui::new(backend.clone(), root, s.reads.clone(), s.wake.clone());
    owner.panel_reads_deferred = (s.workspace_hooks.panel_reads_deferred)(s);
    if let Some(slug) = placement {
        owner.bind_placed(backend, Some(slug));
    }
    s.git.owner = Some(owner);
}

pub(crate) fn detach_session_owner(s: &mut State, backend: Option<&Backend>, is_online: bool) {
    if let Some(owner) = &mut s.git.owner {
        owner.detach_session();
        owner.online(is_online);
    } else if let Some(backend) = backend {
        connected(s, backend);
        online(s, is_online);
    }
}

fn files_has_preview(s: &State) -> bool {
    s.files
        .as_ref()
        .is_some_and(|ui| ui.reader.target().is_some())
}

pub(super) fn sync_files(s: &mut State) {
    if let Some(owner) = &s.git.owner
        && let Some(files) = &mut s.files
    {
        let inventory = owner
            .inventory
            .as_ref()
            .filter(|list| !list.trees.is_empty());
        if files.reader.target().is_some_and(|target| {
            owner.session_checkout_removed()
                || inventory.is_some_and(|list| {
                    !list.trees.iter().any(|tree| {
                        !tree.missing
                            && (codenomad_client::same_server_path(
                                &tree.directory,
                                &target.directory,
                            ) || files.session_preview()
                                && tree.slug == owner.session_slug
                                && tree.service_directory.as_deref().is_some_and(|alias| {
                                    codenomad_client::same_server_path(alias, &target.directory)
                                }))
                    })
                })
        }) {
            files.close_reader();
        }
        if let Some(tree) = owner.tree()
            && !codenomad_client::same_server_path(files.tree.directory(), &tree.directory)
        {
            files.browse(tree.directory.clone());
        }
        files.show(
            owner.shown
                && owner.mode() == Mode::Workspace
                && (inventory.is_none() || owner.tree().is_some()),
        );
    }
}

pub(crate) fn online(s: &mut State, online: bool) {
    if let Some(owner) = &mut s.git.owner {
        owner.online(online);
    }
}

pub(crate) fn event(s: &mut State, event: &WorkspaceEvent) {
    let had_preview = has_preview(s);
    if let Some(owner) = &mut s.git.owner {
        owner.event(event);
    }
    if had_preview && !has_preview(s) {
        s.git.preview_closed_by_event = true;
    }
}

pub(crate) fn poll(s: &mut State, now: f64, tx: &mut rune::Tx) -> bool {
    let preference = diff_preferences(s);
    let workspace_preview = files_has_preview(s);
    let event_closed = std::mem::take(&mut s.git.preview_closed_by_event);
    let had_preview = has_preview(s) || event_closed;
    let can_open_menu = can_open_worktree_menu(s);
    let occluded = worktree_menu_occluded(s);
    let Some(owner) = &mut s.git.owner else {
        return false;
    };
    owner.workspace_preview = workspace_preview;
    let focus = if owner.shown && owner.mode() == Mode::Changes && owner.requests.has_completion() {
        owner
            .changes
            .focus_order(tx.focused().filter(|key| key.starts_with("git-row-")))
    } else {
        None
    };
    let preference_changed = owner.active && apply_preference(owner, preference);
    let closed_by_occlusion = occluded && owner.placement_picker.take().is_some();
    let closed_picker = !can_open_menu && owner.placement_picker.take().is_some();
    if closed_picker && owner.active {
        tx.focus_when_shown("composer", tx.focus_visible());
    }
    let before_inventory = owner.inventory_revision;
    let changed = owner.poll(now) || preference_changed || closed_picker || closed_by_occlusion;
    #[cfg(target_arch = "wasm32")]
    let changed = {
        let (generation, _) = rune_theme_codenomad::markdown::web_renderers();
        if s.git.syntax_generation != generation {
            s.git.syntax_generation = generation;
            owner.reader.state.rest();
            owner.reader.state.invalidate_highlights();
            true
        } else {
            changed
        }
    };
    let inventory_changed = before_inventory != owner.inventory_revision;
    let change_slot = owner.requests.slot(super::Lane::Changes);
    let parked = if owner.requests.mutation.is_none() && !change_slot.busy() && !change_slot.dirty {
        owner.pending_row_focus.take().filter(|_| {
            owner.active && owner.shown && owner.mode() == Mode::Changes && tx.focused().is_none()
        })
    } else {
        None
    };
    if changed
        && let Some(focus) = focus.or(parked)
        && let Some(next) = owner
            .changes
            .focus_after(focus, !owner.backend.session.is_empty())
    {
        tx.focus(next, tx.focus_visible());
    }
    if let Some(deadline) = owner.passive_due {
        tx.wake_after(std::time::Duration::from_secs_f64(
            (deadline - now).max(0.0),
        ));
    }
    if owner.take_files_invalidation()
        && let Some(files) = &mut s.files
    {
        files.refresh(None);
    }
    let init_sessions = if owner.active {
        owner
            .init_sessions
            .take()
            .map(|sessions| (owner.backend.workspace.clone(), sessions))
    } else {
        None
    };
    if let Some((workspace_id, sessions)) = init_sessions {
        let selected = s
            .workspace
            .as_ref()
            .and_then(|ui| ui.active_session())
            .map(str::to_owned);
        let favorites = s.session_actions.favorite_ids();
        let applied = if let Some(launcher) = s.screen.launcher_mut()
            && launcher
                .project
                .as_ref()
                .is_some_and(|project| project.id == workspace_id)
        {
            let protected = launcher.protected_session_ids_for(selected.as_deref(), favorites);
            launcher.apply_directory_refresh_preserving(sessions, selected.as_deref(), &protected);
            true
        } else {
            false
        };
        if applied && let Some(ui) = &mut s.workspace {
            ui.schedule_catalogue();
        }
    }
    let closed_by_event = event_closed && !has_preview(s);
    if inventory_changed {
        super::observe_git_inventory(s, tx);
    }
    if changed || closed_by_event {
        sync_files(s);
        tx.instant();
        restore_reading_if_closed(s, had_preview, tx);
    }
    publish_notice(s);
    changed | closed_by_event | super::menu::poll(s, tx)
}

#[cfg(any(target_arch = "wasm32", test))]
pub(crate) fn poll_notices(s: &mut State, tx: &mut rune::Tx) -> bool {
    let event_closed = std::mem::take(&mut s.git.preview_closed_by_event);
    let had_preview = has_preview(s) || event_closed;
    let changed = if let Some(owner) = s.git.owner.as_mut() {
        let before_inventory = owner.inventory_revision;
        let changed = owner.poll_results();
        if before_inventory != owner.inventory_revision {
            super::observe_git_inventory(s, tx);
        }
        changed
    } else {
        false
    };
    let closed_by_event = event_closed && !has_preview(s);
    if changed || closed_by_event {
        sync_files(s);
        if s.git.owner.as_ref().is_none_or(|owner| owner.active) {
            tx.instant();
            restore_reading_if_closed(s, had_preview, tx);
        }
    }
    publish_notice(s);
    changed || closed_by_event
}

fn publish_notice(s: &mut State) {
    if let Some((backend, (success, message))) = s.git.owner.as_mut().and_then(|owner| {
        owner
            .mutation_notice
            .take()
            .map(|notice| (owner.backend.clone(), notice))
    }) {
        s.notifications
            .enqueue_files_outcome(backend, message.localized(), !success);
    }
}

pub(crate) fn show(s: &mut State, visible: bool) {
    #[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
    if s.git.scene {
        return;
    }
    if let Some(owner) = &mut s.git.owner {
        owner.show(visible);
    }
    sync_files(s);
}

pub(crate) fn mode(s: &State) -> Mode {
    s.git.owner.as_ref().map_or(Mode::Workspace, Ui::mode)
}

pub(crate) enum SessionCheckout<'a> {
    Root,
    Directory(&'a str),
    Pending,
    Removed,
}

/// Resolves the exact checkout for `backend` only when the Git owner matches the same server,
/// connection, workspace, session, and session directory. Never falls back to root when the owner
/// is absent, misaligned, stopped, removed, or has a non-root slug without a confirmed directory.
pub(crate) fn session_checkout<'a>(s: &'a State, backend: &Backend) -> SessionCheckout<'a> {
    let Some(owner) = s.git.owner.as_ref() else {
        return SessionCheckout::Pending;
    };
    if owner.stopped
        || !owner.backend.same_session_scope(backend)
        || owner.backend.session_directory != backend.session_directory
    {
        return SessionCheckout::Pending;
    }
    if owner.session_checkout_removed() {
        return SessionCheckout::Removed;
    }
    if owner.session_slug.is_empty() {
        return SessionCheckout::Pending;
    }
    let project_root = s
        .screen
        .launcher()
        .and_then(|launcher| launcher.project.as_ref())
        .filter(|project| project.id == backend.workspace)
        .map(|project| project.path.as_str());
    if owner.session_slug == "root" {
        if let Some(dir) = backend
            .session_directory
            .as_deref()
            .filter(|dir| !dir.is_empty())
        {
            let matches_root = project_root
                .is_some_and(|root| codenomad_client::same_server_path(dir, root))
                || owner.inventory.as_ref().is_some_and(|inv| {
                    inv.trees.iter().any(|tree| {
                        tree.slug == "root"
                            && (codenomad_client::same_server_path(dir, &tree.directory)
                                || tree.service_directory.as_deref().is_some_and(|svc| {
                                    codenomad_client::same_server_path(dir, svc)
                                }))
                    })
                });
            if !matches_root {
                return SessionCheckout::Pending;
            }
        }
        return SessionCheckout::Root;
    }
    if let Some(inv) = owner.inventory.as_ref()
        && let Some(tree) = inv.trees.iter().find(|t| t.slug == owner.session_slug)
    {
        return if tree.missing {
            SessionCheckout::Removed
        } else {
            SessionCheckout::Directory(&tree.directory)
        };
    }
    match owner
        .backend
        .session_directory
        .as_deref()
        .filter(|dir| !dir.is_empty())
    {
        Some(dir)
            if !project_root.is_some_and(|root| codenomad_client::same_server_path(dir, root)) =>
        {
            SessionCheckout::Directory(dir)
        }
        _ => SessionCheckout::Pending,
    }
}

pub(crate) fn conversation_checkout(
    s: &State,
    workspace_id: &str,
    project_root: &str,
) -> Option<(String, Option<String>)> {
    if let Some(owner) = &s.git.owner
        && owner.backend.workspace == workspace_id
    {
        if owner.session_checkout_removed() {
            return None;
        }
        if !owner.session_slug.is_empty() {
            if owner.session_slug == "root" {
                return Some(("root".into(), Some(project_root.to_owned())));
            }
            let expected = owner
                .inventory
                .as_ref()
                .and_then(|inv| inv.trees.iter().find(|t| t.slug == owner.session_slug))
                .map(|t| t.directory.clone())
                .or_else(|| {
                    owner
                        .backend
                        .session_directory
                        .as_deref()
                        .filter(|dir| !dir.is_empty())
                        .map(str::to_owned)
                });
            return Some((owner.session_slug.clone(), expected));
        }
    }
    Some(("root".into(), Some(project_root.to_owned())))
}

#[cfg(test)]
mod conversation_checkout_tests;

pub(crate) fn files_checkout(s: &State, directory: &str) -> Option<String> {
    let owner = s.git.owner.as_ref()?;
    if let Some(tree) = owner.tree() {
        return codenomad_client::same_server_path(directory, &tree.directory)
            .then(|| tree.slug.clone());
    }
    if owner.slug != "root" {
        return None;
    }
    let project = s.screen.launcher()?.project.as_ref()?;
    codenomad_client::same_server_path(directory, &project.path).then(|| "root".into())
}

pub(crate) fn file_link_scope(s: &State) -> Option<(&Backend, &str)> {
    let owner = s.git.owner.as_ref()?;
    let backend = &owner.backend;
    if backend.session.is_empty()
        || owner.stopped
        || placement_unconfirmed(s)
        || owner.session_checkout_removed()
        || s.workspace
            .as_ref()
            .is_some_and(|ui| ui.active_session() != Some(&backend.session))
    {
        return None;
    }
    let native = backend.session_directory.as_deref()?;
    let host = owner
        .inventory
        .as_ref()
        .and_then(|inventory| {
            inventory
                .trees
                .iter()
                .find(|tree| {
                    !tree.missing
                        && tree.slug == owner.session_slug
                        && tree
                            .service_directory
                            .as_deref()
                            .is_some_and(|path| codenomad_client::same_server_path(path, native))
                })
                .map(|tree| tree.directory.as_str())
        })
        .unwrap_or(native);
    Some((backend, host))
}

pub(crate) fn worktrees_inventory(s: &State) -> Option<&codenomad_client::git::Worktrees> {
    s.git.owner.as_ref()?.inventory.as_ref()
}

pub(crate) fn observe_file_write(s: &mut State, backend: &Backend) {
    if let Some(owner) = s.git.owner.as_mut()
        && owner.backend.workspace == backend.workspace
        && owner.backend.client.same_connection(&backend.client)
    {
        owner.observe_file_write();
    }
}

pub(crate) fn fence_older_worktree_read(s: &mut State, backend: &Backend) {
    if let Some(owner) = s.git.owner.as_mut()
        && owner.backend.workspace == backend.workspace
        && owner.backend.client.same_connection(&backend.client)
    {
        owner.cancel_worktree_read();
        owner.dirty_worktrees_cached();
    }
}

pub(crate) fn placement(s: &State) -> Option<&str> {
    s.git
        .owner
        .as_ref()
        .map(|owner| owner.session_slug.as_str())
}

pub(crate) fn can_open_worktree_menu(s: &State) -> bool {
    matches!(s.phase, crate::Phase::Ready | crate::Phase::Streaming)
        && !s.screen.is_launcher()
        && !placement_unconfirmed(s)
        && s.screen
            .launcher()
            .is_some_and(|launcher| !launcher.pending)
        && s.git.owner.as_ref().is_some_and(|owner| {
            owner.active
                && owner.online
                && !owner.stopped
                && owner.repository() == super::Repository::Git
                && s.workspace.as_ref().and_then(|ui| ui.active_session())
                    == Some(owner.backend.session.as_str())
        })
}

fn worktree_menu_occluded(s: &State) -> bool {
    s.shell.has_floating()
        || s.transcript_display
            .messages
            .confirmation_open(&s.input_scope)
        || s.transcript_display.pictures.preview_open()
}

pub(crate) fn worktree_menu_surface_eligible(s: &State) -> bool {
    can_open_worktree_menu(s) && !worktree_menu_occluded(s)
}

pub(crate) fn placement_picker_open(s: &State) -> bool {
    worktree_menu_surface_eligible(s)
        && s.git
            .owner
            .as_ref()
            .is_some_and(|ui| ui.placement_picker.is_some())
}

pub(crate) fn can_place(s: &State) -> bool {
    s.phase == crate::Phase::Ready
        && can_open_worktree_menu(s)
        && s.workspace
            .as_ref()
            .is_none_or(|ui| ui.can_change_session(s))
        && s.agent
            .as_ref()
            .is_some_and(|agent| !agent.blocked() && !agent.running)
}

impl Binding {
    pub(crate) fn hold_placement_for(&self, server: super::PlacementServer, hold: PlacementHold) {
        let hold = Rc::new(hold);
        self.placement_unconfirmed.borrow_mut().extend(
            hold.members
                .iter()
                .map(|id| ((server.clone(), id.clone()), hold.clone())),
        );
    }
}

#[cfg(test)]
pub(crate) fn hold_placement(s: &mut State, hold: PlacementHold) {
    if let Some(owner) = &s.git.owner {
        s.git
            .hold_placement_for(super::placement_server(&owner.backend), hold);
    }
}

pub(crate) fn placement_unconfirmed(s: &State) -> bool {
    held_family(s).is_some()
        || s.git
            .owner
            .as_ref()
            .is_some_and(|owner| s.shell.worktree_dialogs.placement_pending(&owner.backend))
}

fn held_family(s: &State) -> Option<Rc<PlacementHold>> {
    let owner = s.git.owner.as_ref()?;
    let holds = s.git.placement_unconfirmed.borrow();
    if holds.is_empty() {
        return None;
    }
    let server = super::placement_server(&owner.backend);
    holds.get(&(server, owner.backend.session.clone())).cloned()
}

pub(crate) fn placement_hold(s: &State) -> Option<PlacementHold> {
    let hold = held_family(s)?;
    super::can_reconcile_placement(&s.git.owner.as_ref()?.backend).then(|| (*hold).clone())
}

pub(crate) fn release_placement(s: &mut State, base: &str, hold: &PlacementHold) {
    let Some(owner) = &s.git.owner else {
        return;
    };
    if !hold.answered
        || owner.backend.base != base
        || !super::can_reconcile_placement(&owner.backend)
    {
        return;
    }
    let server = super::placement_server(&owner.backend);
    s.git
        .placement_unconfirmed
        .borrow_mut()
        .retain(|(held_server, id), ids| {
            held_server != &server || !hold.members.contains(id) || ids.as_ref() != hold
        });
}

pub(crate) fn placeable(s: &State, slug: &str) -> bool {
    s.git.owner.as_ref().is_some_and(|owner| {
        slug != owner.session_slug
            && owner.inventory.as_ref().is_some_and(|list| {
                list.trees
                    .iter()
                    .any(|tree| tree.slug == slug && !tree.missing)
            })
    })
}

pub(crate) fn set_mode(s: &mut State, mode: Mode) {
    if let Some(owner) = &mut s.git.owner {
        owner.set_mode(mode);
    }
    sync_files(s);
}

pub(crate) fn has_preview(s: &State) -> bool {
    s.git.owner.as_ref().is_some_and(Ui::has_preview)
}

pub(crate) fn close_preview(s: &mut State) {
    s.git.preview_closed_by_event = false;
    if let Some(owner) = &mut s.git.owner {
        owner.close_preview();
    }
}

pub(crate) fn restore_reading_if_closed(s: &mut State, had_preview: bool, tx: &mut rune::Tx) {
    if had_preview
        && !has_preview(s)
        && !s.screen.is_launcher()
        && !files_has_preview(s)
        && s.git.owner.as_ref().is_none_or(|owner| owner.active)
    {
        super::restore_reading_position(s, tx);
    }
}
