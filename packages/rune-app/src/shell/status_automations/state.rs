//! State machine and polling reconciliation for the session automations panel.

use super::{
    edit::EditForm,
    model::{
        self, SHELL_EXIT_SETTLE_MS, ShellOutputs, TimerDecision, due_refresh_decision,
        earliest_active_due, is_valid_session_scope, resolve_error_message,
        running_refresh_decision, shell_settle_decision, should_arm_shell_settle,
        snapshot_tracked_shells,
    },
    requests::{self, MutationFlight, ReadFlight},
};
use crate::{backend::Backend, platform, strings::t};
use codenomad_client::{
    Receiver,
    automations::{
        Action, AutomationStatus, DeleteDoneOutcome, ListOutcome, MutationOutcome,
        SessionAutomation,
    },
};
use rune::Tx;

pub(crate) struct AutomationsPanel {
    pub(super) backend: Option<Backend>,
    pub(super) online: bool,
    pub(super) visible: bool,
    pub(crate) expanded: bool,
    pub(super) dirty: bool,
    pub(super) loaded: bool,
    pub(super) load_failed: bool,
    pub(super) unsupported: bool,
    was_running: bool,
    due_refresh_watermark_ms: Option<f64>,
    pub(super) due_refresh_attempts: u8,
    due_refresh_next_wall_ms: Option<f64>,
    pub(super) shell_exit_pending: Option<ShellOutputs>,
    pub(super) shell_settle_at_ms: Option<f64>,
    running_refresh_at_ms: Option<f64>,
    pub(super) read: Option<ReadFlight>,
    mutations: Vec<MutationFlight>,
    pub(super) clearing_done: Option<Receiver<DeleteDoneOutcome>>,
    pub(crate) items: Vec<SessionAutomation>,
    pub(crate) can_run_now: bool,
    pub(crate) can_edit: bool,
    pub(super) edit: Option<Box<EditForm>>,
    pub(crate) show_done: bool,
    pub(crate) detail_id: Option<String>,
    pub(crate) confirm_delete_id: Option<String>,
    pub(crate) confirm_delete_done: bool,
    pub(crate) error: Option<String>,
}

impl Default for AutomationsPanel {
    fn default() -> Self {
        Self {
            backend: None,
            online: false,
            visible: false,
            expanded: true,
            dirty: false,
            loaded: false,
            load_failed: false,
            unsupported: false,
            was_running: false,
            due_refresh_watermark_ms: None,
            due_refresh_attempts: 0,
            due_refresh_next_wall_ms: None,
            shell_exit_pending: None,
            shell_settle_at_ms: None,
            running_refresh_at_ms: None,
            read: None,
            mutations: Vec::new(),
            clearing_done: None,
            items: Vec::new(),
            can_run_now: false,
            can_edit: false,
            edit: None,
            show_done: false,
            detail_id: None,
            confirm_delete_id: None,
            confirm_delete_done: false,
            error: None,
        }
    }
}

impl AutomationsPanel {
    pub(in crate::shell) fn customizable(&self) -> bool {
        self.backend.is_some() && !self.unsupported
    }

    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        if backend.is_some_and(|next| self.same_scope(next)) {
            self.online(false);
            return;
        }
        let visible = self.visible;
        let expanded = self.expanded;
        *self = Self {
            visible,
            expanded,
            ..Self::default()
        };
    }

    pub(crate) fn bind(&mut self, backend: &Backend) {
        let online = self.online;
        let visible = self.visible;
        let expanded = self.expanded;
        if !is_valid_session_scope(backend) {
            *self = Self {
                online,
                visible,
                expanded,
                ..Self::default()
            };
            return;
        }
        if !self.same_scope(backend) {
            *self = Self {
                backend: Some(backend.clone()),
                online,
                visible,
                expanded,
                dirty: true,
                ..Self::default()
            };
        } else if self.backend.is_none() {
            self.backend = Some(backend.clone());
            self.dirty = true;
        }
    }

    pub(crate) fn same_scope(&self, next: &Backend) -> bool {
        self.backend
            .as_ref()
            .is_some_and(|prev| prev.same_session_scope(next))
    }

    pub(crate) fn workspace_id(&self) -> Option<&str> {
        self.backend.as_ref().map(|b| b.workspace.as_str())
    }

    pub(crate) fn online(&mut self, online: bool) {
        if self.online != online {
            self.online = online;
            self.dirty = true;
            if !online {
                self.revoke_confirmations();
                self.read = None;
                self.shell_exit_pending = None;
                self.shell_settle_at_ms = None;
            }
        }
    }

    pub(crate) fn synchronized(&mut self) {
        if !self.online {
            self.online(true);
        }
    }

    pub(crate) fn cancel_delete_confirm(&mut self, tx: &mut Tx) -> bool {
        let Some(id) = self.confirm_delete_id.take() else {
            return false;
        };
        tx.return_focus(format!("automation-delete-{id}"), tx.focus_visible());
        tx.instant();
        true
    }

    pub(crate) fn cancel_clear_done_confirm(&mut self, tx: &mut Tx) -> bool {
        if !std::mem::take(&mut self.confirm_delete_done) {
            return false;
        }
        tx.return_focus("status-automations-clear-done", tx.focus_visible());
        tx.instant();
        true
    }

    fn revoke_confirmations(&mut self) {
        self.confirm_delete_id = None;
        self.confirm_delete_done = false;
    }

    fn prune_stale_selections(&mut self) {
        if let Some(detail) = &self.detail_id
            && !self.items.iter().any(|item| &item.id == detail)
        {
            self.detail_id = None;
        }
        if let Some(confirm) = &self.confirm_delete_id
            && !self.items.iter().any(|item| &item.id == confirm)
        {
            self.confirm_delete_id = None;
        }
    }

    pub(crate) fn show(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            if visible {
                self.dirty = true;
            } else {
                self.detail_id = None;
                self.revoke_confirmations();
                self.read = None;
                self.shell_exit_pending = None;
                self.shell_settle_at_ms = None;
            }
        }
    }

    pub(crate) fn invalidate(&mut self) {
        if self.backend.is_some() {
            self.unsupported = false;
            self.shell_exit_pending = None;
            self.shell_settle_at_ms = None;
            self.dirty = true;
        }
    }

    /// Refreshes active or pending-result shell automations on `shell.exited`,
    /// coalescing rapid bursts into any armed 1.5 s settle follow-up.
    pub(crate) fn note_shell_exited(&mut self) {
        if !self.visible || !self.online || self.unsupported || !self.loaded {
            return;
        }
        if self.shell_settle_at_ms.is_some()
            || self.shell_exit_pending.is_some()
            || matches!(self.read, Some((_, _, Some(_))))
        {
            return;
        }
        let before = snapshot_tracked_shells(&self.items);
        if before.is_empty() {
            return;
        }
        self.due_refresh_attempts = 0;
        self.shell_exit_pending = Some(before);
        self.dirty = true;
    }

    pub(crate) fn confirm_open(&self) -> bool {
        self.edit.is_some()
            || self.confirm_delete_id.is_some()
            || self.confirm_delete_done
            || self.detail_id.is_some()
    }

    pub(crate) fn dismiss_confirm(&mut self, tx: &mut Tx) -> bool {
        if self.close_edit(tx) || self.cancel_clear_done_confirm(tx) {
            return true;
        }
        if self.confirm_delete_id.take().is_some() || self.detail_id.take().is_some() {
            return true;
        }
        false
    }

    pub(crate) fn is_busy(&self, id: &str) -> bool {
        self.actions_disabled() || self.mutations.iter().any(|(item_id, _, _)| item_id == id)
    }

    pub(super) fn actions_disabled(&self) -> bool {
        self.unsupported || self.load_failed || self.clearing_done.is_some()
    }

    pub(super) fn refresh_after_mutation(&mut self) {
        if let Some((_, _, Some(before))) = self.read.take() {
            self.shell_exit_pending = Some(before);
        }
        self.dirty = true;
    }

    pub(crate) fn clear_done(&mut self, wake: &rune::Waker) {
        if !self.online || self.actions_disabled() {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let done_ids = model::done_ids(&self.items);
        if done_ids.is_empty() {
            self.confirm_delete_done = false;
            return;
        }
        self.error = None;
        self.clearing_done = Some(requests::spawn_delete_done(backend, done_ids, wake));
    }

    pub(crate) fn run_action(&mut self, id: String, action: Action, wake: &rune::Waker) {
        if !self.online || self.is_busy(&id) || !self.items.iter().any(|item| item.id == id) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.error = None;
        self.mutations
            .push(requests::spawn_mutate(backend, id, action, wake));
    }

    pub(crate) fn poll(
        &mut self,
        running: bool,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
        tx: &mut Tx,
    ) -> bool {
        self.poll_at(
            platform::storage::unix_millis() as f64,
            running,
            reads,
            wake,
            tx,
        )
    }

    pub(crate) fn poll_at(
        &mut self,
        wall_ms: f64,
        running: bool,
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
        tx: &mut Tx,
    ) -> bool {
        let mut changed = false;

        if self.was_running && !running && self.backend.is_some() {
            self.dirty = true;
        }
        self.was_running = running;

        if let Some((_, rx, _)) = &self.read
            && let Ok(outcome) = rx.try_recv()
        {
            let flight_outputs = self.read.take().and_then(|(_, _, outputs)| outputs);
            self.apply_list_outcome(outcome, flight_outputs, wall_ms);
            changed = true;
        }

        changed |= self.poll_edit(tx);

        let mut i = 0;
        while i < self.mutations.len() {
            if let Ok(outcome) = self.mutations[i].2.try_recv() {
                let (id, action, _) = self.mutations.remove(i);
                self.apply_mutation_outcome(id, action, outcome);
                changed = true;
            } else {
                i += 1;
            }
        }

        if let Some(rx) = &self.clearing_done
            && let Ok(outcome) = rx.try_recv()
        {
            self.clearing_done = None;
            self.apply_delete_done_outcome(outcome);
            changed = true;
        }

        if self.visible && self.online && !self.unsupported && self.read.is_none() && !self.dirty {
            self.schedule_shell_settle_refresh(wall_ms, tx);
            if !self.dirty {
                self.schedule_due_refresh(wall_ms, tx);
            }
            if !self.dirty {
                self.schedule_running_refresh(wall_ms, tx);
            }
        }

        if self.visible
            && self.online
            && self.dirty
            && !self.unsupported
            && self.read.is_none()
            && let Some(backend) = self.backend.clone()
        {
            self.dirty = false;
            let flight_outputs = self.shell_exit_pending.take();
            self.read = Some(requests::spawn_list(backend, reads, wake, flight_outputs));
            changed = true;
        }

        changed
    }

    pub(super) fn apply_list_outcome(
        &mut self,
        outcome: ListOutcome,
        flight_outputs: Option<ShellOutputs>,
        wall_ms: f64,
    ) {
        match outcome {
            ListOutcome::Ok {
                items,
                can_run_now,
                can_edit,
            } => {
                let prev_earliest = earliest_active_due(&self.items);
                self.items = items;
                self.can_run_now = can_run_now;
                self.can_edit = can_edit;
                self.loaded = true;
                self.load_failed = false;
                let next_earliest = earliest_active_due(&self.items);
                if prev_earliest != next_earliest {
                    self.due_refresh_watermark_ms = None;
                    self.due_refresh_attempts = 0;
                    self.due_refresh_next_wall_ms = None;
                }
                self.unsupported = false;
                if let Some(before) = flight_outputs {
                    self.shell_settle_at_ms = should_arm_shell_settle(&self.items, &before)
                        .then_some(wall_ms + SHELL_EXIT_SETTLE_MS);
                }
                self.prune_stale_selections();
                if self.confirm_delete_done
                    && !self
                        .items
                        .iter()
                        .any(|item| item.status == AutomationStatus::Done)
                {
                    self.confirm_delete_done = false;
                }
            }
            ListOutcome::Unsupported => {
                self.unsupported = true;
                self.loaded = false;
                self.load_failed = false;
                self.detail_id = None;
                self.edit = None;
                self.revoke_confirmations();
                self.items.clear();
                self.due_refresh_watermark_ms = None;
                self.due_refresh_attempts = 0;
                self.due_refresh_next_wall_ms = None;
                self.shell_exit_pending = None;
                self.shell_settle_at_ms = None;
            }
            ListOutcome::Unavailable => {
                self.load_failed = true;
                self.revoke_confirmations();
            }
        }
    }

    pub(super) fn apply_mutation_outcome(
        &mut self,
        id: String,
        action: Action,
        outcome: MutationOutcome,
    ) {
        match outcome {
            MutationOutcome::Ok(updated) => {
                match action {
                    Action::Delete => {
                        self.items.retain(|item| item.id != id);
                        if self.detail_id.as_deref() == Some(id.as_str()) {
                            self.detail_id = None;
                        }
                        if self.confirm_delete_id.as_deref() == Some(id.as_str()) {
                            self.confirm_delete_id = None;
                        }
                    }
                    Action::Run => {
                        if let Some(fresh) = updated
                            && let Some(slot) = self.items.iter_mut().find(|item| item.id == id)
                        {
                            *slot = *fresh;
                        }
                    }
                    Action::Pause | Action::Resume => {
                        let next_status = if action == Action::Pause {
                            AutomationStatus::Paused
                        } else {
                            AutomationStatus::Active
                        };
                        if let Some(slot) = self.items.iter_mut().find(|item| item.id == id) {
                            if let Some(fresh) = updated {
                                *slot = *fresh;
                            } else {
                                slot.status = next_status;
                                if next_status == AutomationStatus::Paused {
                                    slot.next_due_at = None;
                                }
                            }
                        }
                    }
                }
                self.refresh_after_mutation();
            }
            MutationOutcome::Error { message, upstream } => {
                self.error = Some(resolve_error_message(message, upstream));
            }
        }
    }

    pub(super) fn apply_delete_done_outcome(&mut self, outcome: DeleteDoneOutcome) {
        self.confirm_delete_done = false;
        match outcome {
            DeleteDoneOutcome::Ok { deleted, failed } => {
                if deleted > 0 && failed == 0 {
                    self.items
                        .retain(|item| item.status != AutomationStatus::Done);
                    self.show_done = false;
                    self.prune_stale_selections();
                }
                if failed > 0 {
                    self.error = Some(t("instanceShell.automations.error").to_owned());
                }
                self.refresh_after_mutation();
            }
            DeleteDoneOutcome::Error { message, upstream } => {
                self.error = Some(resolve_error_message(message, upstream));
            }
        }
    }

    fn apply_timer_decision(&mut self, decision: TimerDecision, tx: &mut Tx) {
        match decision {
            TimerDecision::Idle => {}
            TimerDecision::TriggerNow => self.dirty = true,
            TimerDecision::WakeAfter(wait) => tx.wake_after(wait),
        }
    }

    fn schedule_shell_settle_refresh(&mut self, wall_ms: f64, tx: &mut Tx) {
        let decision = shell_settle_decision(&mut self.shell_settle_at_ms, wall_ms);
        self.apply_timer_decision(decision, tx);
    }

    /// Rereads the list while a run is in progress, so its outcome appears once it finishes.
    fn schedule_running_refresh(&mut self, wall_ms: f64, tx: &mut Tx) {
        let any_running = self.items.iter().any(|item| item.running);
        let decision =
            running_refresh_decision(any_running, &mut self.running_refresh_at_ms, wall_ms);
        self.apply_timer_decision(decision, tx);
    }

    pub(super) fn schedule_due_refresh(&mut self, wall_ms: f64, tx: &mut Tx) {
        let decision = due_refresh_decision(
            earliest_active_due(&self.items),
            &mut self.due_refresh_watermark_ms,
            &mut self.due_refresh_attempts,
            &mut self.due_refresh_next_wall_ms,
            wall_ms,
        );
        self.apply_timer_decision(decision, tx);
    }
}
