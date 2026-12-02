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
        self, Action, AutomationAction, AutomationOutcome, AutomationStatus, ListOutcome,
        MutationOutcome, SessionAutomation,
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
use std::collections::HashSet;

const NAME_DISPLAY_LIMIT: usize = 160;
const TOOLTIP_OUTPUT_LIMIT: usize = 240;
const DUE_REFRESH_GRACE_MS: f64 = 1_500.0;
const DUE_REFRESH_RETRY_MS: f64 = 5_000.0;
const DUE_REFRESH_MAX_ATTEMPTS: u8 = 3;

type ReadFlight = (Sender<()>, Receiver<ListOutcome>);

pub(crate) struct AutomationsPanel {
    backend: Option<Backend>,
    online: bool,
    visible: bool,
    dirty: bool,
    unsupported: bool,
    was_running: bool,
    due_refresh_watermark_ms: Option<f64>,
    due_refresh_attempts: u8,
    due_refresh_next_wall_ms: Option<f64>,
    read: Option<ReadFlight>,
    mutations: Vec<(String, Action, Receiver<MutationOutcome>)>,
    pub(crate) items: Vec<SessionAutomation>,
    pub(crate) show_done: bool,
    pub(crate) detail_id: Option<String>,
    pub(crate) confirm_delete_id: Option<String>,
    pub(crate) error: Option<String>,
}

impl Default for AutomationsPanel {
    fn default() -> Self {
        Self {
            backend: None,
            online: false,
            visible: false,
            dirty: false,
            unsupported: false,
            was_running: false,
            due_refresh_watermark_ms: None,
            due_refresh_attempts: 0,
            due_refresh_next_wall_ms: None,
            read: None,
            mutations: Vec::new(),
            items: Vec::new(),
            show_done: false,
            detail_id: None,
            confirm_delete_id: None,
            error: None,
        }
    }
}

impl AutomationsPanel {
    pub(crate) fn attach(&mut self, backend: Option<&Backend>) {
        if backend.is_some_and(|next| self.same_scope(next)) {
            self.online(false);
            return;
        }
        let visible = self.visible;
        *self = Self {
            visible,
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
        if !valid_session {
            *self = Self {
                online,
                visible,
                ..Self::default()
            };
            return;
        }
        if !self.same_scope(backend) {
            *self = Self {
                backend: Some(backend.clone()),
                online,
                visible,
                dirty: true,
                ..Self::default()
            };
        } else if self.backend.is_none() {
            self.backend = Some(backend.clone());
            self.dirty = true;
        }
    }

    pub(crate) fn same_scope(&self, next: &Backend) -> bool {
        self.backend.as_ref().is_some_and(|prev| {
            prev.base == next.base
                && prev.workspace == next.workspace
                && prev.session == next.session
                && prev.client.same_connection(&next.client)
        })
    }

    pub(crate) fn online(&mut self, online: bool) {
        if self.online != online {
            self.online = online;
            self.dirty = true;
            if !online {
                self.read = None;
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

    pub(crate) fn show(&mut self, visible: bool) {
        if self.visible != visible {
            self.visible = visible;
            if visible {
                self.dirty = true;
            } else {
                self.detail_id = None;
                self.confirm_delete_id = None;
                self.read = None;
            }
        }
    }

    pub(crate) fn invalidate(&mut self) {
        if self.backend.is_some() {
            self.unsupported = false;
            self.dirty = true;
        }
    }

    pub(crate) fn confirm_open(&self) -> bool {
        self.confirm_delete_id.is_some() || self.detail_id.is_some()
    }

    pub(crate) fn dismiss_confirm(&mut self, _tx: &mut Tx) -> bool {
        if self.confirm_delete_id.take().is_some() || self.detail_id.take().is_some() {
            return true;
        }
        false
    }

    pub(crate) fn is_busy(&self, id: &str) -> bool {
        self.mutations.iter().any(|(item_id, _, _)| item_id == id)
    }

    pub(crate) fn run_action(&mut self, id: String, action: Action, wake: &rune::Waker) {
        if !self.online || self.is_busy(&id) {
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
        let mut changed = false;

        if self.was_running && !running && self.backend.is_some() {
            self.dirty = true;
        }
        self.was_running = running;

        if let Some((_, rx)) = &self.read
            && let Ok(outcome) = rx.try_recv()
        {
            self.read = None;
            match outcome {
                ListOutcome::Ok(items) => {
                    let prev_earliest = earliest_active_due(&self.items);
                    self.items = items;
                    let next_earliest = earliest_active_due(&self.items);
                    if prev_earliest != next_earliest {
                        self.due_refresh_watermark_ms = None;
                        self.due_refresh_attempts = 0;
                        self.due_refresh_next_wall_ms = None;
                    }
                    self.unsupported = false;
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
                ListOutcome::Unsupported => {
                    self.unsupported = true;
                    self.items.clear();
                    self.due_refresh_watermark_ms = None;
                    self.due_refresh_attempts = 0;
                    self.due_refresh_next_wall_ms = None;
                }
                ListOutcome::Unavailable => {}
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
                        self.dirty = true;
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

        if self.visible && self.online && !self.unsupported && self.read.is_none() && !self.dirty {
            self.schedule_due_refresh(platform::storage::unix_millis() as f64, tx);
        }

        if self.visible
            && self.online
            && self.dirty
            && !self.unsupported
            && self.read.is_none()
            && let Some(backend) = self.backend.clone()
        {
            self.dirty = false;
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
            self.read = Some((cancel_tx, rx));
            changed = true;
        }

        changed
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
    let status_label = t(item.status.i18n_key());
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
        .child(
            layout::action_row()
                .child(
                    layout::button_tx(
                        t("alertDialog.actions.cancel"),
                        false,
                        screen::action_tx(&s.input_scope, |s, tx| {
                            s.status_services.automations.cancel_delete_confirm(tx);
                        }),
                    )
                    .key("automation-delete-cancel")
                    .autofocus(),
                )
                .child(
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
                ),
        )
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

pub(super) fn view(s: &State) -> Option<El> {
    let panel = &s.status_services.automations;
    if panel.items.is_empty() {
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

    let mut children = Vec::new();
    let mut seen = HashSet::new();
    for (idx, item) in live.iter().enumerate() {
        if seen.insert(item.id.clone()) {
            children.push(render_row(s, panel, item, idx > 0));
        }
    }

    if !done.is_empty() {
        let done_label =
            t("instanceShell.automations.doneToggle").replace("{count}", &done.len().to_string());
        let scope = s.input_scope.clone();
        children.push(status_panel::automations_done_toggle(
            &done_label,
            panel.show_done,
            !live.is_empty(),
            move |s: &mut State, _tx| {
                if s.current_scope(&scope) {
                    s.status_services.automations.show_done =
                        !s.status_services.automations.show_done;
                }
            },
        ));
        if panel.show_done {
            for item in &done {
                if seen.insert(item.id.clone()) {
                    children.push(render_row(s, panel, item, true));
                }
            }
        }
    }

    if let Some(err) = &panel.error {
        children.push(settings::palette::save_error(err).key("automations-error"));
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

    Some(status_panel::automations_block(
        t("instanceShell.automations.label"),
        children,
    ))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::files::test_http::Http;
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
            created_at: 1000.0,
            updated_at: 1000.0,
        }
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
}
