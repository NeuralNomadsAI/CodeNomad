mod actions;
mod binding;
mod changes;
mod date;
mod diff;
mod history;
mod lifecycle;
mod menu;
mod placement;
mod preview;
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
mod probes;
mod refresh;
mod request;
mod settle;
#[cfg(test)]
mod test_fixtures;
mod view;
pub(crate) use binding::fence_older_worktree_read;
#[cfg(test)]
pub(crate) use binding::hold_placement;
#[cfg(any(target_arch = "wasm32", test))]
pub(crate) use binding::poll_notices;
pub(crate) use binding::{
    Binding, PlacementHold, SessionCheckout, SessionDirectory, can_open_worktree_menu, can_place,
    close_preview, connected, connected_placed, conversation_checkout, defer_panel_reads,
    detach_session_owner, diff_preferences, dismiss_panel_overlays, dismiss_placement_picker,
    event, file_link_scope, files_checkout, has_preview, is_composing, mode, observe_file_write,
    online, overlay_open, panel_overlay_open, placeable, placement, placement_hold,
    placement_picker_open, placement_unconfirmed, poll, release_placement,
    restore_reading_if_closed, session_checkout, session_directory, set_diff_preferences, set_mode,
    show, worktree_menu_blocked, worktrees_inventory,
};
pub(crate) use diff::DiffPreferences;
pub(crate) use placement::{PlacementServer, can_reconcile_placement, placement_server};
#[cfg(all(feature = "test-support", not(target_arch = "wasm32")))]
pub(crate) use probes::{probe_observable_error, probe_slots_diagnostic};
#[cfg(test)]
pub(crate) use test_fixtures::{
    fixture_commit_draft, fixture_commit_preedit, fixture_inventory, fixture_online,
    fixture_open_picker, fixture_open_placement_picker, fixture_open_preview,
    fixture_unstaged_change, fixture_worktrees,
};
pub(crate) use view::{discard_overlay, panel, reader, session_worktree};

pub(crate) struct ShellHooks {
    pub(crate) observe_git_inventory: fn(&mut crate::State, &mut rune::Tx),
    pub(crate) restore_reading_position: fn(&mut crate::State, &mut rune::Tx),
    pub(crate) open_worktree_create: fn(&mut crate::State, Option<String>, &mut rune::Tx) -> bool,
    pub(crate) open_worktree_folder: fn(&mut crate::State, String, String) -> bool,
    pub(crate) open_worktree_delete:
        fn(&mut crate::State, String, Option<String>, &mut rune::Tx) -> bool,
    pub(crate) worktree_menu_blocked: fn(&crate::State) -> bool,
}

pub(super) fn observe_git_inventory(s: &mut crate::State, tx: &mut rune::Tx) {
    let f = s.git.hooks.observe_git_inventory;
    f(s, tx);
}

pub(super) fn restore_reading_position(s: &mut crate::State, tx: &mut rune::Tx) {
    let f = s.git.hooks.restore_reading_position;
    f(s, tx);
}

/// Whether the Changes panel's discard confirmation covers the window.
pub(crate) fn modal_open(s: &crate::State) -> bool {
    s.git.owner.as_ref().is_some_and(|ui| {
        ui.shown && ui.online && ui.mode == Mode::Changes && ui.pending_discard.is_some()
    })
}

pub(crate) fn current_branch(s: &crate::State) -> Option<String> {
    let slug = placement(s)?;
    let inventory = s.git.owner.as_ref()?.inventory.as_ref()?;
    inventory
        .trees
        .iter()
        .find(|tree| tree.slug == slug)
        .and_then(|tree| tree.branch.clone())
}

pub(crate) fn default_worktree_directory(s: &crate::State) -> Option<String> {
    s.git
        .owner
        .as_ref()?
        .inventory
        .as_ref()?
        .default_directory
        .clone()
}

pub(crate) fn history_worktree<'a>(s: &'a crate::State, slug: &str) -> Option<&'a str> {
    let inventory = s.git.owner.as_ref()?.inventory.as_ref()?;
    if inventory.repository != Repository::Git {
        return None;
    }
    let tree = inventory
        .trees
        .iter()
        .find(|tree| tree.slug == slug && !tree.missing)?;
    Some(
        tree.label
            .as_deref()
            .or(tree.branch.as_deref())
            .unwrap_or(&tree.slug),
    )
}

use crate::platform::{collation::Collation, reads::Reads};
use changes::{Changes, Id};
use codenomad_client::{
    Wake,
    backend::Backend,
    catalog::Sessions,
    git::{Details, GitError, Page, Refusal, Repository, Section, Worktree, Worktrees},
    history::Error,
    same_server_path,
};
use history::History;
use preview::{Preview, Source};
use request::{Completed, GitMessage, Lane, Mutation, MutationKind, Read, Requests, Value};
use rune::edit::TextEdit;
use rune_theme_codenomad::git_diff::{ImageCache, image_cache};
use rune_theme_codenomad::git_panel::ScrollBookmark;
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Mode {
    Workspace,
    Changes,
    History,
}

impl Mode {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Changes => "changes",
            Self::History => "history",
        }
    }

    pub(crate) fn restore(key: &str) -> Option<Self> {
        match key {
            "workspace" => Some(Self::Workspace),
            "changes" => Some(Self::Changes),
            "history" => Some(Self::History),
            _ => None,
        }
    }
}

struct PendingDiscard {
    epoch: u64,
    section: Section,
    row_ids: Vec<Id>,
    paths: Vec<String>,
    also_unstaged: HashSet<String>,
    deleted: HashSet<String>,
    selection_revision: u64,
    focus_order: Option<(Vec<Id>, usize)>,
}

pub(super) struct CachedChoices {
    pub(super) revision: u64,
    pub(super) repository: Repository,
    pub(super) detached: String,
    pub(super) trees_ptr: usize,
    pub(super) trees_len: usize,
    pub(super) choices: Vec<(String, String)>,
}

pub(crate) struct Ui {
    backend: Backend,
    root: Option<String>,
    inventory: Option<Worktrees>,
    inventory_revision: u64,
    worktrees_fresh: bool,
    worktrees_fresh_inflight: bool,
    choices_cache: std::cell::RefCell<Option<CachedChoices>>,
    slug: String,
    session_slug: String,
    workspace_preview: bool,
    scope: std::rc::Rc<()>,
    tree_epoch: u64,
    index_revision: u64,
    index_checked: Option<u64>,
    picker: bool,
    placement_picker: bool,
    zones: [[f32; 4]; 2],
    body_bounds: [f32; 4],
    active: bool,
    online: bool,
    shown: bool,
    panel_reads_deferred: bool,
    stopped: bool,
    clock: f64,
    passive_due: Option<f64>,
    passive_started: Option<f64>,
    last_passive: Option<f64>,
    mode: Mode,
    hide_whitespace: bool,
    filter: TextEdit,
    history: History,
    changes: Changes,
    checkout_drafts: HashMap<String, (u64, String)>,
    menu: rune_theme_codenomad::action_menu::State<crate::State>,
    open_menu: Option<Id>,
    changes_scroll: ScrollBookmark,
    history_scroll: ScrollBookmark,
    detail_scroll: ScrollBookmark,
    reader: diff::Reader,
    images: ImageCache,
    preview: Option<Preview>,
    preview_revision: u64,
    reconcile_revision: Option<u64>,
    pending_row_focus: Option<(Vec<Id>, usize)>,
    pending_discard: Option<PendingDiscard>,
    mutation_message: Option<(bool, GitMessage)>,
    mutation_notice: Option<(bool, GitMessage)>,
    invalidated_files: bool,
    init_sessions: Option<Sessions>,
    collation: Option<Collation>,
    requests: Requests,
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod amend_tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod discard_amend_tests;
#[cfg(test)]
mod tests;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod worktree_menu_and_staging_tests;

#[cfg(test)]
impl Ui {
    pub(crate) fn commit_message(&self) -> &str {
        &self.changes.draft.text
    }
}
