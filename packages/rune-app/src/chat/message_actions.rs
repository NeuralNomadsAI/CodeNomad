#[cfg(all(test, not(target_arch = "wasm32")))]
use crate::{Phase, platform};
use crate::{State, backend::Backend, history::Row};
#[cfg(all(test, not(target_arch = "wasm32")))]
use codenomad_client::bounded;
use codenomad_client::{
    Receiver, Sender,
    backend::HistoryFence,
    message_actions::{PrunePartTarget, PrunePreview},
};
#[cfg(all(test, not(target_arch = "wasm32")))]
use rune::Tx;
use std::{collections::VecDeque, rc::Weak};

mod dispatch;
mod forks;
mod menu;
mod pruning;
mod revert;
mod state;
#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;

pub(in crate::chat) use codenomad_client::message_actions::{
    PrunePartIdentity as PartIdentity, PrunePartTarget as PartTarget,
};
pub(crate) use dispatch::poll;
use dispatch::start;
pub(crate) use forks::Forks;
pub(crate) use menu::error_overlay;
pub(super) use menu::{
    PartActions, actions_with_id, overlays, part_menu_open, queued_actions, queued_actions_open,
    resize_queue_focus, restore, touch_actions,
};
pub(crate) use pruning::refresh_after_session_prune;
pub(in crate::chat) use pruning::{
    can_delete_parts, delete_parts_with_focus, has_backend, reasoning_target, show_delete_parts,
    tool_target,
};
pub(crate) use revert::{read_revert, undo_last};
use state::available;
pub(crate) use state::has_authoritative_history;
pub(in crate::chat) use state::{can_fork, can_revert};

/// Whether the message menu offers its writes, fork and edit.
#[cfg(test)]
pub(crate) fn writes(s: &State) -> [bool; 3] {
    [available(s), can_fork(s), can_revert(s)]
}

/// Entering Shell consumes `!` and can leave the text unchanged.
pub(super) type DraftSnapshot = Box<dyn Fn(&State) -> bool>;

#[cfg(test)]
pub(super) fn empty_draft_snapshot() -> DraftSnapshot {
    Box::new(|s: &State| {
        s.draft.text.is_empty() && s.composer.draft.attachments.is_empty() && !s.composer.shell_mode
    })
}

/// What the cleanup of the response ending at `anchor` removes, once confirmed.
pub(super) struct PruneConfirmation {
    anchor: String,
    previews: Vec<PrunePreview>,
}

#[derive(Clone)]
pub(super) enum ReturnFocus {
    Control(String),
    Message {
        action: &'static str,
        segment: String,
    },
}

enum ErrorMessage {
    Key(&'static str),
    Text(String),
}

struct ActionError {
    scope: Weak<()>,
    title: &'static str,
    message: ErrorMessage,
    return_focus: Option<ReturnFocus>,
}

enum Window {
    Unverified,
    Admitted(usize, String),
    Rechecking(usize, String),
    Invalidated,
}

impl Default for Window {
    fn default() -> Self {
        Self::Unverified
    }
}

#[derive(Default)]
pub(crate) struct Actions {
    backend: Option<Backend>,
    boundary: Option<String>,
    window: Window,
    boundary_confirmed: bool,
    refresh_boundary: bool,
    retried_boundary: bool,
    /// The connection was lost since the last read: an undo made then was never announced.
    unheard: bool,
    /// Fires when a failed read of the boundary is asked once more.
    retry: Option<Receiver<()>>,
    read: Option<(
        HistoryFence,
        Receiver<codenomad_client::history::Result<Option<String>>>,
    )>,
    job: Option<Job>,
    revert_read: Option<Sender<()>>,
    confirmation: Option<(Weak<()>, PruneConfirmation, Option<ReturnFocus>)>,
    errors: VecDeque<ActionError>,
    menu: rune_theme_codenomad::action_menu::State<State>,
    open_menu: Option<menu::Target>,
    pub(crate) speech: super::speech::Playback,
}

struct Job {
    scope: Weak<()>,
    cancel: Sender<()>,
    returned: Receiver<codenomad_client::history::Result<Outcome>>,
    error_title: &'static str,
    error: &'static str,
    reread: bool,
    pruning_turns: Vec<String>,
    pruning_parts: Vec<PrunePartTarget>,
    return_focus: Option<ReturnFocus>,
    /// The composer draft when a revert was clicked: the reverted prompt replaces it, but not
    /// text typed while the revert was in flight.
    draft_at_start: DraftSnapshot,
}

enum Intent {
    Edit(Row),
    Restore,
    PreviewPrune(String),
    Prune(PruneConfirmation),
    PruneParts(Vec<PrunePartTarget>),
}

enum Outcome {
    Edit { id: String, text: String },
    Restore,
    PreviewPrune(PruneConfirmation),
    Pruned,
}

#[cfg(test)]
pub(in crate::chat) fn delete_parts(s: &mut State, targets: Vec<PrunePartTarget>) {
    delete_parts_with_focus(s, None, targets);
}
