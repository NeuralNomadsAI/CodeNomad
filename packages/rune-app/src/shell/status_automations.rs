//! Right-panel Status: session `/automation` block.
//! Lists live automations (sorted failed -> active by nextDueAt -> paused) above the Status
//! sections, with pause/resume, delete confirmation, detail card, and collapsible finished list.

use crate::{
    State,
    backend::Backend,
    platform, screen,
    strings::{locale, t},
};
use codenomad_client::{
    Receiver, Sender,
    automations::{
        self, Action, AutomationAction, AutomationOutcome, AutomationStatus, DeleteDoneOutcome,
        ListOutcome, MutationOutcome, SessionAutomation,
    },
    bounded,
};
use rune::{El, Tx, col, text};
use rune_theme_codenomad::{
    Space, TextRole,
    layout::{self, Layout},
    settings,
    status_panel::{self, AutomationBadgeTone},
};
use std::collections::{HashMap, HashSet};

const AUTOMATIONS_INFO_KEY: &str = "automations";
const NAME_DISPLAY_LIMIT: usize = 160;
const TOOLTIP_OUTPUT_LIMIT: usize = 240;
const DUE_REFRESH_GRACE_MS: f64 = 1_500.0;
const DUE_REFRESH_RETRY_MS: f64 = 5_000.0;
const DUE_REFRESH_MAX_ATTEMPTS: u8 = 3;
const SHELL_EXIT_SETTLE_MS: f64 = 1_500.0;
const RUNNING_REFRESH_MS: f64 = 2_000.0;

type ShellOutputs = HashMap<String, Option<String>>;
type ReadFlight = (Sender<()>, Receiver<ListOutcome>, Option<ShellOutputs>);

pub(crate) struct AutomationsPanel {
    backend: Option<Backend>,
    online: bool,
    visible: bool,
    pub(crate) expanded: bool,
    dirty: bool,
    loaded: bool,
    load_failed: bool,
    unsupported: bool,
    was_running: bool,
    due_refresh_watermark_ms: Option<f64>,
    due_refresh_attempts: u8,
    due_refresh_next_wall_ms: Option<f64>,
    shell_exit_pending: Option<ShellOutputs>,
    shell_settle_at_ms: Option<f64>,
    running_refresh_at_ms: Option<f64>,
    read: Option<ReadFlight>,
    mutations: Vec<(String, Action, Receiver<MutationOutcome>)>,
    clearing_done: Option<Receiver<DeleteDoneOutcome>>,
    pub(crate) items: Vec<SessionAutomation>,
    pub(crate) can_run_now: bool,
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
            show_done: false,
            detail_id: None,
            confirm_delete_id: None,
            confirm_delete_done: false,
            error: None,
        }
    }
}

impl AutomationsPanel {
    pub(super) fn customizable(&self) -> bool {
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
        let valid_session = backend.session.starts_with("ses")
            && backend.session.len() > 3
            && !backend.session.starts_with("ses_cn_schedule_")
            && !backend.workspace.is_empty();
        let online = self.online;
        let visible = self.visible;
        let expanded = self.expanded;
        if !valid_session {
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
        let before: ShellOutputs = tracked_shells(&self.items)
            .map(|item| (item.id.clone(), item.last_output.clone()))
            .collect();
        if before.is_empty() {
            return;
        }
        self.due_refresh_attempts = 0;
        self.shell_exit_pending = Some(before);
        self.dirty = true;
    }

    pub(crate) fn confirm_open(&self) -> bool {
        self.confirm_delete_id.is_some() || self.confirm_delete_done || self.detail_id.is_some()
    }

    pub(crate) fn dismiss_confirm(&mut self, tx: &mut Tx) -> bool {
        if self.cancel_clear_done_confirm(tx) {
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

    fn actions_disabled(&self) -> bool {
        self.unsupported || self.load_failed || self.clearing_done.is_some()
    }

    fn refresh_after_mutation(&mut self) {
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
        let done_ids: Vec<String> = self
            .items
            .iter()
            .filter(|item| item.status == AutomationStatus::Done)
            .map(|item| item.id.clone())
            .collect();
        if done_ids.is_empty() {
            self.confirm_delete_done = false;
            return;
        }
        self.error = None;
        let (tx, rx) = bounded(1);
        let wake = wake.clone();
        let workspace = backend.workspace.clone();
        let session = backend.session.clone();
        platform::spawn(async move {
            let outcome = automations::delete_done(&backend, &workspace, &session, &done_ids).await;
            let _ = tx.send(outcome).await;
            wake();
        });
        self.clearing_done = Some(rx);
    }

    pub(crate) fn run_action(&mut self, id: String, action: Action, wake: &rune::Waker) {
        if !self.online || self.is_busy(&id) || !self.items.iter().any(|item| item.id == id) {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        self.error = None;
        let (tx, rx) = bounded(1);
        let wake = wake.clone();
        let workspace = backend.workspace.clone();
        let session = backend.session.clone();
        let automation_id = id.clone();
        platform::spawn(async move {
            let outcome =
                automations::mutate(&backend, &workspace, &session, &automation_id, action).await;
            let _ = tx.send(outcome).await;
            wake();
        });
        self.mutations.push((id, action, rx));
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
            match outcome {
                ListOutcome::Ok { items, can_run_now } => {
                    let prev_earliest = earliest_active_due(&self.items);
                    self.items = items;
                    self.can_run_now = can_run_now;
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
                        // Run can publish its new count before the shell output.
                        self.shell_settle_at_ms = tracked_shells(&self.items)
                            .any(|item| {
                                before.get(&item.id).is_some_and(|old| {
                                    item.last_output.is_none() || old == &item.last_output
                                })
                            })
                            .then_some(wall_ms + SHELL_EXIT_SETTLE_MS);
                    }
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
            changed = true;
        }

        let mut i = 0;
        while i < self.mutations.len() {
            if let Ok(outcome) = self.mutations[i].2.try_recv() {
                let (id, action, _) = self.mutations.remove(i);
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
                                    && let Some(slot) =
                                        self.items.iter_mut().find(|item| item.id == id)
                                {
                                    *slot = fresh;
                                }
                            }
                            Action::Pause | Action::Resume => {
                                let next_status = if action == Action::Pause {
                                    AutomationStatus::Paused
                                } else {
                                    AutomationStatus::Active
                                };
                                if let Some(slot) = self.items.iter_mut().find(|item| item.id == id)
                                {
                                    if let Some(fresh) = updated {
                                        *slot = fresh;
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
                        let fallback = t("instanceShell.automations.error");
                        self.error = Some(if upstream {
                            message.unwrap_or_else(|| fallback.to_owned())
                        } else {
                            fallback.to_owned()
                        });
                    }
                }
                changed = true;
            } else {
                i += 1;
            }
        }

        if let Some(rx) = &self.clearing_done
            && let Ok(outcome) = rx.try_recv()
        {
            self.clearing_done = None;
            self.confirm_delete_done = false;
            match outcome {
                DeleteDoneOutcome::Ok { deleted, failed } => {
                    if deleted > 0 && failed == 0 {
                        self.items
                            .retain(|item| item.status != AutomationStatus::Done);
                        self.show_done = false;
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
                    if failed > 0 {
                        self.error = Some(t("instanceShell.automations.error").to_owned());
                    }
                    self.refresh_after_mutation();
                }
                DeleteDoneOutcome::Error { message, upstream } => {
                    let fallback = t("instanceShell.automations.error");
                    self.error = Some(if upstream {
                        message.unwrap_or_else(|| fallback.to_owned())
                    } else {
                        fallback.to_owned()
                    });
                }
            }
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
            let (cancel_tx, cancel_rx) = bounded(1);
            let (out_tx, rx) = bounded(1);
            let gate = reads.clone();
            let wake = wake.clone();
            let workspace = backend.workspace.clone();
            let session = backend.session.clone();
            platform::spawn(async move {
                let Some(_permit) = gate.background(&cancel_rx).await else {
                    return;
                };
                let Some(outcome) = platform::reads::cancellable(
                    &cancel_rx,
                    automations::list(&backend, &workspace, &session),
                )
                .await
                else {
                    return;
                };
                if cancel_rx.try_recv().is_err() {
                    let _ = out_tx.send(outcome).await;
                    wake();
                }
            });
            self.read = Some((cancel_tx, rx, flight_outputs));
            changed = true;
        }

        changed
    }

    fn schedule_shell_settle_refresh(&mut self, wall_ms: f64, tx: &mut Tx) {
        let Some(target_ms) = self.shell_settle_at_ms else {
            return;
        };
        if wall_ms >= target_ms {
            self.shell_settle_at_ms = None;
            self.dirty = true;
        } else {
            let wait_ms = (target_ms - wall_ms).clamp(50.0, SHELL_EXIT_SETTLE_MS);
            tx.wake_after(std::time::Duration::from_millis(wait_ms.ceil() as u64));
        }
    }

    /// Rereads the list while a run is in progress, so its outcome appears once it finishes.
    fn schedule_running_refresh(&mut self, wall_ms: f64, tx: &mut Tx) {
        if !self.items.iter().any(|item| item.running) {
            self.running_refresh_at_ms = None;
            return;
        }
        let target_ms = *self
            .running_refresh_at_ms
            .get_or_insert(wall_ms + RUNNING_REFRESH_MS);
        if wall_ms >= target_ms {
            self.running_refresh_at_ms = None;
            self.dirty = true;
        } else {
            let wait_ms = (target_ms - wall_ms).clamp(50.0, RUNNING_REFRESH_MS);
            tx.wake_after(std::time::Duration::from_millis(wait_ms.ceil() as u64));
        }
    }

    fn schedule_due_refresh(&mut self, wall_ms: f64, tx: &mut Tx) {
        let Some(due) = earliest_active_due(&self.items) else {
            self.due_refresh_watermark_ms = None;
            self.due_refresh_attempts = 0;
            self.due_refresh_next_wall_ms = None;
            return;
        };
        if self.due_refresh_watermark_ms != Some(due) {
            self.due_refresh_watermark_ms = Some(due);
            self.due_refresh_attempts = 0;
            self.due_refresh_next_wall_ms = Some(due + DUE_REFRESH_GRACE_MS);
        }
        if self.due_refresh_attempts >= DUE_REFRESH_MAX_ATTEMPTS {
            return;
        }
        let Some(target_ms) = self.due_refresh_next_wall_ms else {
            return;
        };
        if wall_ms >= target_ms {
            self.dirty = true;
            self.due_refresh_attempts += 1;
            self.due_refresh_next_wall_ms = (self.due_refresh_attempts < DUE_REFRESH_MAX_ATTEMPTS)
                .then_some(wall_ms + DUE_REFRESH_RETRY_MS);
        } else {
            let wait_ms = (target_ms - wall_ms).clamp(50.0, 3_600_000.0);
            tx.wake_after(std::time::Duration::from_millis(wait_ms.ceil() as u64));
        }
    }
}

fn tracked_shells(items: &[SessionAutomation]) -> impl Iterator<Item = &SessionAutomation> {
    items.iter().filter(|item| {
        matches!(item.action, AutomationAction::Shell { .. })
            && (item.status == AutomationStatus::Active
                || (item.status == AutomationStatus::Done
                    && item.last_output.is_none()
                    && item.last_outcome.is_none()))
    })
}

fn earliest_active_due(items: &[SessionAutomation]) -> Option<f64> {
    items
        .iter()
        .filter(|item| item.status == AutomationStatus::Active)
        .filter_map(|item| item.next_due_at.filter(|due| due.is_finite() && *due > 0.0))
        .reduce(f64::min)
}

fn bounded_text(input: &str, limit: usize) -> String {
    let mut chars = input.chars();
    let head: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn format_short_due(epoch_ms: f64, loc: &str) -> String {
    if !epoch_ms.is_finite() || epoch_ms <= 0.0 {
        return String::new();
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let secs = (epoch_ms / 1000.0).floor() as i64;
        let now_secs = (platform::storage::unix_millis() / 1000) as i64;
        if let Some((y, m, d, h, min)) = codenomad_host_process::local_clock(secs) {
            let same_day = codenomad_host_process::local_clock(now_secs)
                .is_some_and(|(ny, nm, nd, _, _)| ny == y && nm == m && nd == d);
            if same_day {
                let mut stamp = if loc == "en" {
                    format!(
                        "{}:{min:02} {}",
                        (h + 11) % 12 + 1,
                        if h < 12 { "AM" } else { "PM" }
                    )
                } else if matches!(loc, "es" | "he" | "ja") {
                    format!("{h}:{min:02}")
                } else {
                    format!("{h:02}:{min:02}")
                };
                if loc == "ne" {
                    stamp = stamp
                        .chars()
                        .map(|ch| {
                            ch.to_digit(10)
                                .and_then(|d| char::from_u32('०' as u32 + d))
                                .unwrap_or(ch)
                        })
                        .collect();
                }
                return stamp;
            }
        }
    }
    super::status_usage::date::short_local(epoch_ms, loc).unwrap_or_default()
}

fn format_meta(item: &SessionAutomation, loc: &str) -> String {
    let schedule = if item.status == AutomationStatus::Active
        && let Some(due) = item.next_due_at
    {
        let short = format_short_due(due, loc);
        if short.is_empty() {
            item.trigger.summary()
        } else {
            short
        }
    } else {
        item.trigger.summary()
    };
    if item.run_count > 0 {
        let runs = t("instanceShell.automations.runsShort")
            .replace("{count}", &item.run_count.to_string());
        format!("{schedule} · {runs}")
    } else {
        schedule
    }
}

fn format_tooltip(item: &SessionAutomation, loc: &str) -> String {
    let mut lines = vec![bounded_text(&item.name, NAME_DISPLAY_LIMIT)];
    let mut trig = item.trigger.summary();
    if !item.trigger.is_event() && !item.tz.is_empty() {
        trig.push_str(&format!(" ({})", item.tz));
    }
    lines.push(trig);
    if let Some(due) = item.next_due_at
        && let Some(date) = super::status_usage::date::short_local(due, loc)
    {
        lines.push(t("instanceShell.automations.tooltip.nextRun").replace("{date}", &date));
    }
    if let Some(last) = item.last_run_at
        && let Some(date) = super::status_usage::date::short_local(last, loc)
    {
        let mut line = t("instanceShell.automations.tooltip.lastRun").replace("{date}", &date);
        if let Some(outcome) = item.last_outcome {
            line.push_str(" · ");
            line.push_str(t(outcome.i18n_key()));
        }
        lines.push(line);
    } else if let Some(outcome) = item.last_outcome {
        lines.push(t(outcome.i18n_key()).to_owned());
    }
    if let Some(output) = item.last_output.as_deref().filter(|s| !s.is_empty()) {
        lines.push(bounded_text(output, TOOLTIP_OUTPUT_LIMIT));
    }
    lines.join("\n")
}

fn badge_tone(item: &SessionAutomation) -> AutomationBadgeTone {
    if item.last_outcome == Some(AutomationOutcome::Failed) {
        return AutomationBadgeTone::Failed;
    }
    match item.status {
        AutomationStatus::Active => AutomationBadgeTone::Active,
        AutomationStatus::Paused => AutomationBadgeTone::Paused,
        AutomationStatus::Done => AutomationBadgeTone::Done,
    }
}

fn render_row(
    s: &State,
    panel: &AutomationsPanel,
    item: &SessionAutomation,
    show_divider: bool,
) -> El {
    let loc = locale();
    let id = item.id.clone();
    let busy = panel.is_busy(&id);
    let name = bounded_text(&item.name, NAME_DISPLAY_LIMIT);
    let meta = format_meta(item, loc);
    let tooltip = format_tooltip(item, loc);
    let status_label = t(if item.running {
        "instanceShell.automations.status.running"
    } else {
        item.status.i18n_key()
    });
    let tone = badge_tone(item);

    let detail_id = id.clone();
    let scope_detail = s.input_scope.clone();
    let on_detail = move |s: &mut State, _tx: &mut Tx| {
        if s.current_scope(&scope_detail) {
            let panel = &mut s.status_services.automations;
            panel.detail_id = if panel.detail_id.as_deref() == Some(detail_id.as_str()) {
                None
            } else {
                Some(detail_id.clone())
            };
        }
    };

    let run_action = (panel.can_run_now
        && !item.running
        && item.status == AutomationStatus::Active
        && !item.trigger.is_event())
    .then(|| {
        let target_id = id.clone();
        let scope_run = s.input_scope.clone();
        let handler: Box<dyn Fn(&mut State, &mut Tx)> = Box::new(move |s: &mut State, _tx| {
            if s.current_scope(&scope_run) {
                let wake = s.wake.clone();
                s.status_services
                    .automations
                    .run_action(target_id.clone(), Action::Run, &wake);
            }
        });
        (t("instanceShell.automations.actions.runNow"), handler)
    });

    let pause_action = (item.status != AutomationStatus::Done).then(|| {
        let paused = item.status == AutomationStatus::Paused;
        let toggle_label = t(if paused {
            "instanceShell.automations.actions.resume"
        } else {
            "instanceShell.automations.actions.pause"
        });
        let target_id = id.clone();
        let next_action = if paused {
            Action::Resume
        } else {
            Action::Pause
        };
        let scope_toggle = s.input_scope.clone();
        let handler: Box<dyn Fn(&mut State, &mut Tx)> = Box::new(move |s: &mut State, _tx| {
            if s.current_scope(&scope_toggle) {
                let wake = s.wake.clone();
                s.status_services
                    .automations
                    .run_action(target_id.clone(), next_action, &wake);
            }
        });
        (paused, toggle_label, handler)
    });

    let delete_id = id.clone();
    let scope_del = s.input_scope.clone();
    let on_delete = move |s: &mut State, _tx: &mut Tx| {
        if s.current_scope(&scope_del) {
            s.status_services.automations.confirm_delete_id = Some(delete_id.clone());
        }
    };

    status_panel::automation_row(
        &id,
        status_label,
        tone,
        &name,
        &meta,
        &tooltip,
        show_divider,
        busy,
        on_detail,
        run_action,
        pause_action,
        t("instanceShell.automations.actions.delete"),
        on_delete,
    )
}

fn confirm_delete_card(s: &State, item: &SessionAutomation, busy: bool) -> El {
    let title = t("instanceShell.automations.delete.title");
    let message = t("instanceShell.automations.delete.message")
        .replace("{name}", &bounded_text(&item.name, 120));
    let target_id = item.id.clone();
    let return_key = format!("automation-delete-{}", item.id);
    let modal_scope = s.input_scope.clone();
    let escape_scope = s.input_scope.clone();
    col()
        .key("automation-delete-confirm")
        .full_width()
        .inset_surface()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .role("alertdialog")
        .label(title)
        .description(&message)
        .focus_return(return_key)
        .modal_tx(true, move |s: &mut State, tx| {
            if s.current_scope(&modal_scope) {
                s.status_services.automations.cancel_delete_confirm(tx);
            }
        })
        .child(text(title).text_role(TextRole::Button).role("heading"))
        .child(settings::stats::caption(&message))
        .child(rune_theme_codenomad::button::confirm_footer(
            layout::button_tx(
                t("alertDialog.actions.cancel"),
                false,
                screen::action_tx(&s.input_scope, |s, tx| {
                    s.status_services.automations.cancel_delete_confirm(tx);
                }),
            )
            .key("automation-delete-cancel")
            .autofocus(),
            layout::danger_button(
                t("instanceShell.automations.actions.delete"),
                busy,
                screen::action(&s.input_scope, move |s| {
                    let wake = s.wake.clone();
                    s.status_services.automations.run_action(
                        target_id.clone(),
                        Action::Delete,
                        &wake,
                    );
                }),
            )
            .key("automation-delete-accept"),
        ))
        .on_key(move |s: &mut State, key, tx| {
            if s.current_scope(&escape_scope)
                && !tx.key_repeat()
                && key.mods == rune::Mods::default()
                && key.key == rune::Key::Escape
            {
                s.status_services.automations.cancel_delete_confirm(tx)
            } else {
                false
            }
        })
}

fn detail_card(s: &State, item: &SessionAutomation) -> El {
    let loc = locale();
    let mut rows = vec![
        format!(
            "{}: {}",
            t("instanceShell.automations.detail.status"),
            t(item.status.i18n_key())
        ),
        format!(
            "{}: {}",
            t("instanceShell.automations.detail.trigger"),
            item.trigger.summary()
        ),
        format!(
            "{}: {}",
            t("instanceShell.automations.detail.runs"),
            item.run_count
        ),
    ];
    if let Some(due) = item.next_due_at
        && let Some(date) = super::status_usage::date::short_local(due, loc)
    {
        rows.push(format!(
            "{}: {date}",
            t("instanceShell.automations.detail.nextRun")
        ));
    }
    if let Some(last) = item.last_run_at
        && let Some(date) = super::status_usage::date::short_local(last, loc)
    {
        rows.push(format!(
            "{}: {date}",
            t("instanceShell.automations.detail.lastRun")
        ));
    }
    if let Some(outcome) = item.last_outcome {
        rows.push(format!(
            "{}: {}",
            t("instanceShell.automations.detail.lastOutcome"),
            t(outcome.i18n_key())
        ));
    }
    let action_detail = match &item.action {
        AutomationAction::Prompt { prompt, .. } => format!(
            "{}: {}",
            t("instanceShell.automations.detail.action.prompt"),
            bounded_text(prompt, 240)
        ),
        AutomationAction::Shell { command } => format!(
            "{}: {}",
            t("instanceShell.automations.detail.action.shell"),
            bounded_text(command, 240)
        ),
        AutomationAction::Code { code } => format!(
            "{}: {}",
            t("instanceShell.automations.detail.action.code"),
            bounded_text(code, 240)
        ),
    };
    rows.push(action_detail);
    if let Some(output) = item.last_output.as_deref().filter(|s| !s.is_empty()) {
        rows.push(format!(
            "{}: {}",
            t("instanceShell.automations.detail.lastOutput"),
            bounded_text(output, 240)
        ));
    }

    col()
        .key("automation-detail-card")
        .full_width()
        .inset_surface()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .role("region")
        .label(&item.name)
        .child(
            text(&item.name)
                .text_role(TextRole::Button)
                .role("heading")
                .wrap(),
        )
        .child(settings::stats::caption(rows.join("\n")))
        .child(
            layout::action_row().child(
                layout::button(
                    t("settings.providers.actions.close"),
                    false,
                    screen::action(&s.input_scope, |s| {
                        s.status_services.automations.detail_id = None;
                    }),
                )
                .key("automation-detail-close"),
            ),
        )
}

fn confirm_clear_done_card(s: &State, count: usize, busy: bool) -> El {
    let title = t("instanceShell.automations.clearDone.title");
    let message =
        t("instanceShell.automations.clearDone.message").replace("{count}", &count.to_string());
    let escape_scope = s.input_scope.clone();
    let modal_scope = s.input_scope.clone();
    col()
        .key("automation-clear-done-confirm")
        .full_width()
        .inset_surface()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .role("alertdialog")
        .label(title)
        .description(&message)
        .modal_tx(true, move |s: &mut State, tx| {
            if s.current_scope(&modal_scope) {
                s.status_services.automations.cancel_clear_done_confirm(tx);
            }
        })
        .child(
            text(title)
                .text_role(TextRole::Button)
                .role("heading")
                .wrap(),
        )
        .child(text(&message).text_role(TextRole::Small).wrap())
        .child(rune_theme_codenomad::button::confirm_footer(
            layout::button_tx(
                t("alertDialog.actions.cancel"),
                busy,
                screen::action_tx(&s.input_scope, |s, tx| {
                    s.status_services.automations.cancel_clear_done_confirm(tx);
                }),
            )
            .key("automation-clear-done-cancel")
            .autofocus(),
            layout::danger_button(
                t("instanceShell.automations.clearDone.confirm"),
                busy,
                screen::action(&s.input_scope, |s| {
                    let wake = s.wake.clone();
                    s.status_services.automations.clear_done(&wake);
                }),
            )
            .key("automation-clear-done-accept"),
        ))
        .on_key(move |s: &mut State, key, tx| {
            if s.current_scope(&escape_scope)
                && !tx.key_repeat()
                && key.mods == rune::Mods::default()
                && key.key == rune::Key::Escape
            {
                s.status_services.automations.cancel_clear_done_confirm(tx)
            } else {
                false
            }
        })
}

pub(super) fn view(s: &State) -> Option<El> {
    let panel = &s.status_services.automations;
    if panel.items.is_empty() && panel.error.is_none() && !panel.load_failed {
        return None;
    }

    let mut live: Vec<SessionAutomation> = panel
        .items
        .iter()
        .filter(|item| item.status != AutomationStatus::Done)
        .cloned()
        .collect();
    let mut done: Vec<SessionAutomation> = panel
        .items
        .iter()
        .filter(|item| item.status == AutomationStatus::Done)
        .cloned()
        .collect();
    automations::sort_live(&mut live);
    automations::sort_done(&mut done);

    let title = t("instanceShell.automations.label");
    let info = super::right_panel::section_info_tip(
        s,
        "status-automations-info",
        AUTOMATIONS_INFO_KEY,
        title,
        t("instanceShell.rightPanel.sections.automations.tooltip"),
    );

    let collapsed_summary = if panel.expanded {
        None
    } else {
        let mut parts = Vec::new();
        let active = live
            .iter()
            .filter(|item| item.status == AutomationStatus::Active)
            .count();
        if active > 0 {
            parts.push(format!(
                "{} {}",
                active,
                t("instanceShell.automations.status.active")
            ));
        }
        if !done.is_empty() {
            parts.push(
                t("instanceShell.automations.doneToggle")
                    .replace("{count}", &done.len().to_string()),
            );
        }
        (!parts.is_empty()).then(|| parts.join(" · "))
    };

    let body = if panel.expanded {
        let mut children = Vec::new();
        let mut seen = HashSet::new();
        for (idx, item) in live.iter().enumerate() {
            if seen.insert(item.id.clone()) {
                children.push(render_row(s, panel, item, idx > 0));
            }
        }

        if !done.is_empty() {
            let done_label = t("instanceShell.automations.doneToggle")
                .replace("{count}", &done.len().to_string());
            let scope = s.input_scope.clone();
            let clear_scope = s.input_scope.clone();
            let clearing = panel.actions_disabled();
            children.push(status_panel::automations_done_toggle_with_clear(
                &done_label,
                panel.show_done,
                !live.is_empty(),
                move |s: &mut State, _tx| {
                    if s.current_scope(&scope) {
                        s.status_services.automations.show_done =
                            !s.status_services.automations.show_done;
                    }
                },
                Some((
                    t("instanceShell.automations.actions.clearDone"),
                    clearing,
                    Box::new(move |s: &mut State, _tx| {
                        if s.current_scope(&clear_scope) {
                            s.status_services.automations.confirm_delete_id = None;
                            s.status_services.automations.confirm_delete_done = true;
                        }
                    }),
                )),
            ));
            if panel.confirm_delete_done {
                children.push(confirm_clear_done_card(s, done.len(), clearing));
            }
            if panel.show_done {
                for item in &done {
                    if seen.insert(item.id.clone()) {
                        children.push(render_row(s, panel, item, true));
                    }
                }
            }
        }

        if panel.load_failed {
            children.push(rune_theme_codenomad::feedback::retry_row(
                t("integrations.line.failed"),
                layout::button(
                    t("instanceShell.rightPanel.actions.refresh"),
                    !panel.online || panel.read.is_some(),
                    screen::action(&s.input_scope, |s| {
                        s.status_services.automations.invalidate()
                    }),
                ),
            ));
        }
        if let Some(err) = &panel.error {
            children
                .push(rune_theme_codenomad::feedback::inline_error(err).key("automations-error"));
        }

        if let Some(confirm_id) = &panel.confirm_delete_id
            && let Some(item) = panel.items.iter().find(|i| &i.id == confirm_id)
        {
            children.push(confirm_delete_card(s, item, panel.is_busy(confirm_id)));
        }

        if let Some(detail_id) = &panel.detail_id
            && let Some(item) = panel.items.iter().find(|i| &i.id == detail_id)
        {
            children.push(detail_card(s, item));
        }

        Some(status_panel::automations_block(title, children))
    } else {
        None
    };

    Some(super::right_panel::status_section_with_header(
        s,
        "status-automations",
        title,
        panel.expanded,
        None,
        collapsed_summary.as_deref(),
        Some(info),
        body,
        screen::action(&s.input_scope, |s| {
            s.status_services.automations.expanded = !s.status_services.automations.expanded;
            super::right_panel::close_info_tip(s, AUTOMATIONS_INFO_KEY);
        }),
    ))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::files::test_http::{Http, wait};
    use codenomad_client::automations::AutomationTrigger;

    fn sample_active(due_ms: Option<f64>) -> SessionAutomation {
        SessionAutomation {
            id: "aut_1".into(),
            name: "Check".into(),
            status: AutomationStatus::Active,
            trigger: AutomationTrigger::Every {
                every: "5 minutes".into(),
                tz: None,
            },
            tz: "UTC".into(),
            action: AutomationAction::Prompt {
                prompt: "Ping".into(),
                target_session: None,
                target_subagent: None,
            },
            run_count: 1,
            next_due_at: due_ms,
            last_run_at: None,
            last_outcome: None,
            last_output: None,
            expires: None,
            state_json: None,
            running: false,
            created_at: 1000.0,
            updated_at: 1000.0,
        }
    }

    async fn settle_list(s: &mut State) {
        settle_list_at(s, 1003.0).await;
    }

    async fn settle_list_at(s: &mut State, wall_ms: f64) {
        let p = &mut s.status_services.automations;
        let mut tx = Tx::default();
        wait(async {
            while p.read.is_some() {
                p.poll_at(wall_ms, false, &s.reads, &s.wake, &mut tx);
                tokio::task::yield_now().await;
            }
        })
        .await;
    }

    #[test]
    fn debug_shell_status_r2_older_unsupported_list_keeps_newer_command_error() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            let p = &mut s.status_services.automations;
            p.bind(&http.backend);
            p.online(true);
            p.show(true);
            p.loaded = true;
            p.items = vec![sample_active(None)];
            let mut tx = Tx::default();
            p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
            let old = http.accept().await;
            p.run_action("aut_1".into(), Action::Pause, &s.wake);
            let pause = http.accept().await;
            assert!(pause.header.contains("/automations/aut_1/pause "));
            pause
                .reply(
                    409,
                    serde_json::json!({"upstream":true,"error":"Pause refused"}),
                )
                .await;
            wait(async {
                while p.is_busy("aut_1") {
                    p.poll_at(1001.0, false, &s.reads, &s.wake, &mut tx);
                    tokio::task::yield_now().await;
                }
            })
            .await;
            assert_eq!(p.error.as_deref(), Some("Pause refused"));
            let _ = old
                .try_reply(200, serde_json::json!({"status":"unsupported"}))
                .await;
            settle_list(&mut s).await;
            assert_eq!(
                s.status_services.automations.error.as_deref(),
                Some("Pause refused")
            );
            let mut rt = rune::Runtime::new(
                s,
                |s, cx| layout::render(cx, |_| view(s).unwrap_or_else(col)),
                (360.0, 420.0),
                rune::Env::new(true, 1.0),
            );
            rt.frame(0.0);
            assert!(
                rt.accessibility_json()
                    .to_string()
                    .contains("Pause refused")
            );
        });
    }

    #[test]
    fn debug_shell_status_s4_late_list_cannot_restore_deleted_automation() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            let p = &mut s.status_services.automations;
            p.bind(&http.backend);
            p.online(true);
            p.show(true);
            p.loaded = true;
            p.items = vec![sample_active(None)];
            let mut tx = Tx::default();
            p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
            let old = http.accept().await;
            assert!(
                old.header
                    .starts_with("GET /api/workspaces/owned/sessions/session/automations ")
            );
            p.confirm_delete_id = Some("aut_1".into());
            p.run_action("aut_1".into(), Action::Delete, &s.wake);
            let delete = http.accept().await;
            assert!(
                delete.header.starts_with(
                    "DELETE /api/workspaces/owned/sessions/session/automations/aut_1 "
                )
            );
            delete.reply(200, serde_json::json!({"status":"ok"})).await;
            wait(async {
                while p.is_busy("aut_1") {
                    p.poll_at(1001.0, false, &s.reads, &s.wake, &mut tx);
                    tokio::task::yield_now().await;
                }
            })
            .await;
            assert!(p.items.is_empty());
            let _ = old
                .try_reply(
                    200,
                    serde_json::json!({
                        "status":"ok", "automations":[{
                            "id":"aut_1", "name":"Check", "status":"active",
                            "trigger":{"type":"every","every":"5 minutes"},
                            "action":{"type":"prompt","prompt":"Ping"},
                            "runCount":1, "createdAt":1000, "updatedAt":1000
                        }]
                    }),
                )
                .await;
            let followup = tokio::spawn(async move {
                let req = http.accept().await;
                assert!(req.header.starts_with("GET "));
                req.reply(200, serde_json::json!({"status":"unavailable"}))
                    .await;
            });
            settle_list(&mut s).await;
            followup.await.unwrap();
            assert!(
                s.status_services.automations.items.is_empty(),
                "old GET resurrected the deleted automation"
            );
        });
    }

    #[test]
    fn debug_shell_status_s5_unavailable_first_list_shows_load_error() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            let p = &mut s.status_services.automations;
            p.bind(&http.backend);
            p.online(true);
            p.show(true);
            let mut tx = Tx::default();
            p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
            http.accept()
                .await
                .reply(200, serde_json::json!({"status":"unavailable"}))
                .await;
            settle_list(&mut s).await;
            let mut rt = rune::Runtime::new(
                s,
                |s, cx| layout::render(cx, |_| view(s).unwrap_or_else(col)),
                (360.0, 420.0),
                rune::Env::new(true, 1.0),
            );
            rt.frame(0.0);
            assert!(
                rt.elements().iter().any(|e| e.role == "alert"),
                "missing load error"
            );
        });
    }

    #[test]
    fn debug_shell_status_s5_unavailable_list_blocks_bulk_clear_until_recovery() {
        use serde_json::json;

        async fn refresh(s: &mut State, http: &Http, body: serde_json::Value) {
            let p = &mut s.status_services.automations;
            p.invalidate();
            p.poll_at(1000.0, false, &s.reads, &s.wake, &mut Tx::default());
            let req = http.accept().await;
            assert!(
                req.header
                    .starts_with("GET /api/workspaces/owned/sessions/ses_bulk/automations ")
            );
            req.reply(200, body).await;
            settle_list(s).await;
        }

        platform::block_on(async {
            let mut http = Http::new().await;
            http.backend.session = "ses_bulk".into();
            let mut s = crate::init();
            s.status_services.bind(&http.backend);
            s.status_services.online(true);
            s.status_services.show(true);
            let valid = json!({"status":"ok","automations":[{
                "id":"aut_done", "name":"Check", "status":"done",
                "trigger":{"type":"every","every":"5 minutes"},
                "action":{"type":"prompt","prompt":"Ping"},
                "runCount":1, "createdAt":1000, "updatedAt":1000
            }]});
            refresh(&mut s, &http, valid.clone()).await;
            let mut rt = rune::Runtime::new(
                s,
                |s, cx| layout::render(cx, |_| col().full_width().full_height().children(view(s))),
                (360.0, 640.0),
                rune::Env::new(true, 1.0),
            );
            let click = |rt: &mut rune::Runtime<State>, key: &str| {
                let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.1);
            };
            rt.frame(0.0);
            click(&mut rt, "status-automations-clear-done");
            assert!(rt.find("automation-clear-done-accept").is_some());

            // An incomplete envelope is rejected as Unavailable before the user confirms.
            refresh(&mut rt.state, &http, json!({"status":"ok"})).await;
            rt.update(|s, _| s.status_services.automations.clear_done(&s.wake));
            http.quiet().await;
            rt.update(|s, tx| {
                s.status_services.automations.cancel_clear_done_confirm(tx);
            });

            refresh(&mut rt.state, &http, valid).await;
            rt.update(|_, _| {});
            rt.frame(0.1);
            click(&mut rt, "status-automations-clear-done");
            click(&mut rt, "automation-clear-done-accept");
            let req = http.accept().await;
            assert!(
                req.header.starts_with(
                    "DELETE /api/workspaces/owned/sessions/ses_bulk/automations/done "
                )
            );
            req.reply(200, json!({"status":"ok","deleted":1,"failed":0}))
                .await;
        });
    }

    #[test]
    fn debug_shell_status_s6_unsupported_list_releases_delete_modal() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            s.status_services.bind(&http.backend);
            s.status_services.online(true);
            s.status_services.show(true);
            let p = &mut s.status_services.automations;
            p.items = vec![sample_active(None)];
            p.loaded = true;
            p.confirm_delete_id = Some("aut_1".into());
            assert!(crate::shell::shortcuts::modal_open(&s));
            let p = &mut s.status_services.automations;
            let mut tx = Tx::default();
            p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
            http.accept()
                .await
                .reply(200, serde_json::json!({"status":"unsupported"}))
                .await;
            settle_list(&mut s).await;
            assert!(view(&s).is_none());
            assert!(
                !crate::shell::shortcuts::modal_open(&s),
                "invisible confirmation still blocks shortcuts"
            );
        });
    }

    #[test]
    fn debug_shell_status_s9_folded_active_count_excludes_paused() {
        let mut s = crate::init();
        let mut paused = sample_active(None);
        paused.id = "aut_paused".into();
        paused.status = AutomationStatus::Paused;
        s.status_services.automations.items = vec![sample_active(Some(10_000.0)), paused];
        crate::strings::with_locale("en", || {
            let mut rt = rune::Runtime::new(
                s,
                |s, cx| layout::render(cx, |_| view(s).unwrap()),
                (360.0, 420.0),
                rune::Env::new(true, 1.0),
            );
            rt.frame(0.0);
            let (x, y) = rt.find("trigger").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.1);
            assert!(!rt.state.status_services.automations.expanded);
            let header = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("trigger"))
                .unwrap();
            let active = t(AutomationStatus::Active.i18n_key());
            assert!(
                header
                    .label
                    .as_deref()
                    .is_some_and(|label| label.contains(&format!("1 {active}"))),
                "expected one active automation, got {:?}",
                header.label
            );
        });
    }

    #[test]
    fn bind_preserves_online_and_visible_across_session_switches() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut panel = AutomationsPanel::default();
            panel.online(true);
            panel.show(true);
            let mut b1 = http.backend.clone();
            b1.session = "ses_alpha".into();
            panel.bind(&b1);
            assert!(panel.online, "bind must preserve online state");
            assert!(panel.visible, "bind must preserve visible state");
            assert!(panel.dirty, "bind on new session must mark dirty");

            panel.dirty = false;
            let mut b2 = http.backend.clone();
            b2.session = "ses_beta".into();
            panel.bind(&b2);
            assert!(
                panel.online,
                "switching sessions must keep online=true so reads fire immediately"
            );
            assert!(panel.visible);
            assert!(panel.dirty);
        });
    }

    #[test]
    fn due_refresh_triggers_after_grace_and_caps_retries() {
        let mut panel = AutomationsPanel::default();
        panel.items = vec![sample_active(Some(10_000.0))];
        let mut tx = Tx::default();

        // Before due + grace: schedules wake, does not mark dirty.
        panel.schedule_due_refresh(10_500.0, &mut tx);
        assert!(!panel.dirty);
        assert_eq!(panel.due_refresh_attempts, 0);

        // Past due + grace: marks dirty up to DUE_REFRESH_MAX_ATTEMPTS.
        panel.schedule_due_refresh(11_500.0, &mut tx);
        assert!(panel.dirty);
        assert_eq!(panel.due_refresh_attempts, 1);

        panel.dirty = false;
        panel.schedule_due_refresh(16_500.0, &mut tx);
        assert!(panel.dirty);
        assert_eq!(panel.due_refresh_attempts, 2);

        panel.dirty = false;
        panel.schedule_due_refresh(21_500.0, &mut tx);
        assert!(panel.dirty);
        assert_eq!(panel.due_refresh_attempts, 3);

        // Further ticks stay quiet until nextDueAt advances.
        panel.dirty = false;
        panel.schedule_due_refresh(99_000.0, &mut tx);
        assert!(!panel.dirty);
    }

    #[test]
    fn confirm_delete_card_is_modal_autofocuses_cancel_dismisses_on_escape_and_restores_focus() {
        let mut state = crate::init();
        state.status_services.automations.items = vec![sample_active(Some(10_000.0))];
        state.status_services.automations.confirm_delete_id = Some("aut_1".into());
        let mut rt = rune::Runtime::new(
            state,
            |s, cx| {
                crate::strings::with_locale("en", || {
                    layout::render(cx, |_| view(s).unwrap_or_else(col))
                })
            },
            (360.0, 420.0),
            rune::Env::new(true, 1.0),
        );
        let focused_key = |rt: &mut rune::Runtime<State>| -> Option<String> {
            let mut out = None;
            rt.update(|_, tx| out = tx.focused().map(str::to_owned));
            out
        };
        rt.frame(0.0);
        rt.frame(0.016);

        let elements = rt.elements();
        let dialog = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("automation-delete-confirm"))
            .expect("delete confirmation dialog");
        assert_eq!(dialog.role, "alertdialog");
        let cancel = elements
            .iter()
            .find(|el| el.key.as_deref() == Some("automation-delete-cancel"))
            .expect("cancel button");
        let expected_cancel = crate::strings::with_locale("en", || t("alertDialog.actions.cancel"));
        assert_eq!(
            cancel.label.as_deref(),
            Some(expected_cancel),
            "cancel button must use alertDialog.actions.cancel"
        );
        assert_eq!(
            focused_key(&mut rt).as_deref(),
            Some("automation-delete-cancel"),
            "modal alertdialog must autofocus cancel button"
        );

        rt.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        rt.frame(0.016);
        rt.frame(0.016);
        assert_eq!(
            rt.state.status_services.automations.confirm_delete_id, None,
            "Escape must dismiss delete confirmation"
        );
        assert_eq!(
            focused_key(&mut rt).as_deref(),
            Some("automation-delete-aut_1"),
            "dismissing delete confirmation must restore focus to triggering delete button"
        );
    }

    fn sample_shell(
        id: &str,
        status: AutomationStatus,
        last_outcome: Option<AutomationOutcome>,
        last_output: Option<&str>,
    ) -> SessionAutomation {
        SessionAutomation {
            id: id.into(),
            name: "Shell".into(),
            status,
            trigger: AutomationTrigger::Every {
                every: "5 minutes".into(),
                tz: None,
            },
            tz: "UTC".into(),
            action: AutomationAction::Shell {
                command: "npm test".into(),
            },
            run_count: 1,
            next_due_at: None,
            last_run_at: None,
            last_outcome,
            last_output: last_output.map(str::to_owned),
            expires: None,
            state_json: None,
            running: false,
            created_at: 1000.0,
            updated_at: 1000.0,
        }
    }

    fn active_shell_list() -> serde_json::Value {
        serde_json::json!({
            "status": "ok",
            "automations": [{
                "id": "aut_active",
                "name": "Shell",
                "status": "active",
                "trigger": { "type": "every", "every": "5 minutes" },
                "tz": "UTC",
                "action": { "type": "shell", "command": "npm test" },
                "runCount": 1,
                "createdAt": 1000.0,
                "updatedAt": 1000.0
            }]
        })
    }

    #[test]
    fn debug_shell_status_r2_delete_preserves_shell_settle_read() {
        shell_settle_after_delete(false, AutomationStatus::Done, false);
    }

    #[test]
    fn debug_shell_status_r2_bulk_clear_preserves_shell_settle_read() {
        shell_settle_after_delete(true, AutomationStatus::Done, false);
    }

    #[test]
    fn review_window_deleting_an_active_shell_preserves_the_other_shells_settle_read() {
        shell_settle_after_delete(false, AutomationStatus::Active, false);
    }

    #[test]
    fn convergence_shell_read_observing_delete_before_ack_still_checks_remaining_output() {
        shell_settle_after_delete(false, AutomationStatus::Active, true);
    }

    #[test]
    fn final_window_manual_run_updates_count_before_shell_output_arrives() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            let p = &mut s.status_services.automations;
            p.bind(&http.backend);
            p.online(true);
            p.show(true);
            p.loaded = true;
            p.can_run_now = true;
            p.items = vec![sample_shell(
                "aut_active",
                AutomationStatus::Active,
                None,
                None,
            )];
            p.run_action("aut_active".into(), Action::Run, &s.wake);
            let run = http.accept().await;
            assert!(run.header.contains("/automations/aut_active/run "));
            let mut tx = Tx::default();
            p.note_shell_exited();
            p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
            let old = http.accept().await;
            assert!(old.header.starts_with("GET "));
            let mut list = active_shell_list();
            list["automations"][0]["runCount"] = 2.into();
            list["automations"][0]["updatedAt"] = 1001.into();
            run.reply(
                200,
                serde_json::json!({"status":"ok","automation":list["automations"][0]}),
            )
            .await;
            wait(async {
                while p.is_busy("aut_active") {
                    p.poll_at(1002.0, false, &s.reads, &s.wake, &mut tx);
                    tokio::task::yield_now().await;
                }
            })
            .await;
            assert_eq!(p.items[0].run_count, 2);
            drop(old);
            expect_delayed_shell_output(&mut s, &http, list).await;
        });
    }

    fn shell_settle_after_delete(bulk: bool, removed_status: AutomationStatus, list_first: bool) {
        platform::block_on(async {
            let http = Http::new().await;
            let mut s = crate::init();
            let p = &mut s.status_services.automations;
            p.bind(&http.backend);
            p.online(true);
            p.show(true);
            p.loaded = true;
            let removed = if removed_status == AutomationStatus::Active {
                sample_shell("aut_b", removed_status, None, None)
            } else {
                sample_shell(
                    "aut_done",
                    removed_status,
                    Some(AutomationOutcome::Fired),
                    Some("ok"),
                )
            };
            let target = removed.id.clone();
            p.items = vec![
                sample_shell("aut_active", AutomationStatus::Active, None, None),
                removed,
            ];
            let mut tx = Tx::default();
            p.note_shell_exited();
            p.poll_at(1000.0, false, &s.reads, &s.wake, &mut tx);
            let old = http.accept().await;
            if bulk {
                p.clear_done(&s.wake);
            } else {
                p.run_action(target.clone(), Action::Delete, &s.wake);
            }
            let delete = http.accept().await;
            assert!(delete.header.starts_with("DELETE "));
            let old = if list_first {
                old.reply(200, active_shell_list()).await;
                settle_list_at(&mut s, 1003.0).await;
                assert_eq!(s.status_services.automations.items.len(), 1);
                None
            } else {
                Some(old)
            };
            let p = &mut s.status_services.automations;
            delete
                .reply(
                    200,
                    serde_json::json!({"status":"ok","deleted":1,"failed":0}),
                )
                .await;
            wait(async {
                while p.is_busy(&target) {
                    p.poll_at(1003.0, false, &s.reads, &s.wake, &mut tx);
                    tokio::task::yield_now().await;
                }
            })
            .await;
            assert_eq!(p.items.len(), 1);
            drop(old);
            expect_delayed_shell_output(&mut s, &http, active_shell_list()).await;
        });
    }

    async fn expect_delayed_shell_output(
        s: &mut State,
        http: &Http,
        mut settled: serde_json::Value,
    ) {
        let replacement = http.accept().await;
        assert!(replacement.header.starts_with("GET "));
        replacement.reply(200, settled.clone()).await;
        settle_list_at(s, 1003.0).await;
        let mut tx = Tx::default();
        let p = &mut s.status_services.automations;
        p.poll_at(2502.0, false, &s.reads, &s.wake, &mut tx);
        assert!(p.read.is_none());
        p.poll_at(2503.0, false, &s.reads, &s.wake, &mut tx);
        assert!(
            p.read.is_some(),
            "missing shell result refresh 1.5 s after replacement GET"
        );
        let followup = http.accept().await;
        assert!(followup.header.starts_with("GET "));
        settled["automations"][0]["lastOutput"] = "finished".into();
        followup.reply(200, settled).await;
        settle_list_at(s, 2504.0).await;
        assert_eq!(
            s.status_services.automations.items[0]
                .last_output
                .as_deref(),
            Some("finished")
        );
    }

    #[test]
    fn shell_exited_filters_relevant_automations_and_coalesces_settle_bursts() {
        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session = "ses_shell".into();

            let mut panel = AutomationsPanel::default();
            panel.online(true);
            panel.show(true);
            panel.bind(&backend);
            panel.dirty = false;
            panel.loaded = true;

            // Paused and already-finished shell automations are ignored.
            panel.items = vec![
                sample_shell("aut_paused", AutomationStatus::Paused, None, None),
                sample_shell(
                    "aut_done",
                    AutomationStatus::Done,
                    Some(AutomationOutcome::Fired),
                    Some("ok"),
                ),
            ];
            panel.note_shell_exited();
            assert!(
                !panel.dirty,
                "paused or completed shell automations with output must not refresh"
            );

            // Pending-result done shell automation (no outcome/output yet) DOES refresh.
            panel.items = vec![sample_shell(
                "aut_pending",
                AutomationStatus::Done,
                None,
                None,
            )];
            panel.note_shell_exited();
            assert!(
                panel.dirty,
                "done shell automation with pending result must refresh on shell.exited"
            );

            // Active shell automation: immediate refresh + 1.5s coalesced settle timer.
            let active_row = sample_shell("aut_active", AutomationStatus::Active, None, None);
            let server = tokio::spawn({
                let body = active_shell_list();
                async move {
                    // 1. Immediate refresh on first shell.exited.
                    let r1 = http.accept().await;
                    assert!(r1.header.contains("/sessions/ses_shell/automations"));
                    r1.reply(200, body.clone()).await;
                    // 2. Single coalesced follow-up after 1.5s settle delay.
                    let r2 = http.accept().await;
                    assert!(r2.header.contains("/sessions/ses_shell/automations"));
                    r2.reply(200, body).await;
                }
            });

            panel.dirty = false;
            panel.shell_exit_pending = None;
            panel.shell_settle_at_ms = None;
            panel.items = vec![active_row];
            let reads = crate::platform::reads::Reads::default();
            let wake: rune::Waker = std::sync::Arc::new(|| {});
            let mut tx = Tx::default();

            panel.note_shell_exited();
            assert!(panel.dirty);
            panel.poll_at(10_000.0, false, &reads, &wake, &mut tx);
            assert!(panel.read.is_some());

            // Rapid burst while immediate refresh is in flight coalesces cleanly.
            panel.note_shell_exited();
            assert!(!panel.dirty);

            // Wait for immediate read to complete with unchanged signature -> arms 1.5s settle timer.
            for _ in 0..50 {
                if panel.poll_at(10_050.0, false, &reads, &wake, &mut tx) && panel.read.is_none() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(panel.read.is_none());
            assert_eq!(panel.shell_settle_at_ms, Some(11_550.0));

            // Second shell.exited while settle timer is armed must NOT trigger an immediate read.
            panel.note_shell_exited();
            assert!(!panel.dirty);
            panel.poll_at(11_000.0, false, &reads, &wake, &mut tx);
            assert!(
                panel.read.is_none(),
                "before 1.5s settle deadline, no read starts"
            );

            // At +1.5s, fires the single coalesced follow-up read.
            panel.poll_at(11_550.0, false, &reads, &wake, &mut tx);
            assert!(
                panel.read.is_some(),
                "single coalesced follow-up fires at +1.5s"
            );
            assert!(panel.shell_settle_at_ms.is_none());

            for _ in 0..50 {
                if panel.poll_at(11_600.0, false, &reads, &wake, &mut tx) && panel.read.is_none() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            assert!(panel.read.is_none());
            assert!(
                panel.shell_settle_at_ms.is_none(),
                "follow-up does not arm an unbounded chain"
            );
            server.await.unwrap();
        });
    }

    #[test]
    fn automations_section_uses_secondary_surface_and_bulk_clears_done() {
        use rune::{Env, Runtime, col};
        use rune_theme_codenomad::layout::{self, Layout};

        crate::platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session = "ses_bulk".into();

            let mut s = crate::init();
            s.show_chat();
            s.status_services.bind(&backend);
            s.status_services.online(true);
            s.status_services.show(true);
            s.status_services.automations.dirty = false;
            s.status_services.automations.items = vec![
                sample_active(None),
                sample_shell(
                    "aut_done_1",
                    AutomationStatus::Done,
                    Some(AutomationOutcome::Fired),
                    None,
                ),
                sample_shell(
                    "aut_done_2",
                    AutomationStatus::Done,
                    Some(AutomationOutcome::Fired),
                    None,
                ),
            ];

            let render = |s: &State, cx: &mut rune::Cx<State>| {
                layout::render(cx, |_| {
                    crate::strings::with_locale("en", || {
                        col()
                            .full_width()
                            .full_height()
                            .children(view(s))
                            .child(col().secondary_surface().key("ref-secondary"))
                            .child(col().reading_surface().key("ref-canvas"))
                    })
                })
            };

            let mut rt = Runtime::new(s, render, (360.0, 640.0), Env::new(true, 1.0));
            rt.frame(0.0);
            let elements = rt.elements();
            let block = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("status-automations-block"))
                .expect("automations block");
            let ref_secondary = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("ref-secondary"))
                .unwrap();
            let ref_canvas = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("ref-canvas"))
                .unwrap();
            assert_eq!(
                block.fill, ref_secondary.fill,
                "automations block must use surface-secondary (not black surface-canvas)"
            );
            assert_ne!(block.fill, ref_canvas.fill);

            // Clicking the clear-done button opens the confirmation alertdialog; Escape cancels it.
            let clear_btn = elements
                .iter()
                .find(|el| el.key.as_deref() == Some("status-automations-clear-done"))
                .expect("clear-done button on Done toggle row");
            let cx = clear_btn.rect[0] + clear_btn.rect[2] * 0.5;
            let cy = clear_btn.rect[1] + clear_btn.rect[3] * 0.5;
            rt.pointer_down(cx, cy);
            rt.pointer_up(cx, cy);
            rt.frame(0.1);
            rt.frame(0.1);
            assert!(rt.state.status_services.automations.confirm_delete_done);
            assert!(
                rt.elements()
                    .iter()
                    .any(|el| el.key.as_deref() == Some("automation-clear-done-confirm"))
            );

            // Escape cancels the confirmation and restores focus to the clear-done button.
            rt.key(rune::KeyEvent {
                key: rune::Key::Escape,
                mods: rune::Mods::default(),
            });
            rt.frame(0.2);
            rt.frame(0.2);
            assert!(!rt.state.status_services.automations.confirm_delete_done);

            // Confirming bulk clear sends DELETE .../automations/done and removes done items.
            let server = tokio::spawn(async move {
                let req = http.accept().await;
                assert!(
                    req.header.starts_with(
                        "DELETE /api/workspaces/owned/sessions/ses_bulk/automations/done "
                    ),
                    "{}",
                    req.header
                );
                req.reply(
                    200,
                    serde_json::json!({ "status": "ok", "deleted": 2, "failed": 0 }),
                )
                .await;
            });
            rt.update(|s, _| {
                let wake = s.wake.clone();
                s.status_services.automations.clear_done(&wake);
            });
            for _ in 0..50 {
                let mut tx = Tx::default();
                let done = rt.state.status_services.automations.poll_at(
                    1000.0,
                    false,
                    &rt.state.reads,
                    &rt.state.wake,
                    &mut tx,
                );
                if done && rt.state.status_services.automations.clearing_done.is_none() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            server.await.unwrap();
            assert_eq!(rt.state.status_services.automations.items.len(), 1);
            assert_eq!(rt.state.status_services.automations.items[0].id, "aut_1");
        });
    }

    #[test]
    fn run_now_button_renders_only_for_active_non_event_automations_when_supported() {
        let mut active_timer = sample_active(None);
        active_timer.id = "aut_timer".into();
        let mut paused_timer = sample_active(None);
        paused_timer.id = "aut_paused".into();
        paused_timer.status = AutomationStatus::Paused;
        let mut event_item = sample_active(None);
        event_item.id = "aut_event".into();
        event_item.trigger = AutomationTrigger::Event {
            server: "git".into(),
            event: "push".into(),
        };

        let render = |s: &State, cx: &mut rune::Cx<State>| {
            crate::strings::with_locale("en", || {
                layout::render(cx, |_| view(s).unwrap_or_else(col))
            })
        };

        let mut unsupported = crate::init();
        unsupported.status_services.automations.can_run_now = false;
        unsupported.status_services.automations.items = vec![active_timer.clone()];
        let mut rt = rune::Runtime::new(
            unsupported,
            render,
            (360.0, 420.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        assert!(rt.find("automation-run-aut_timer").is_none());

        let mut supported = crate::init();
        supported.status_services.automations.can_run_now = true;
        supported.status_services.automations.items = vec![active_timer, paused_timer, event_item];
        let mut rt =
            rune::Runtime::new(supported, render, (360.0, 420.0), rune::Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.find("automation-run-aut_timer").is_some());
        assert!(rt.find("automation-run-aut_paused").is_none());
        assert!(rt.find("automation-run-aut_event").is_none());
    }
}
