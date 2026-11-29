//! Right-panel Status: Session `/automation` block (ST1).
//! Lists live automations (sorted failed -> active by nextDueAt -> paused) above the Status
//! sections, with pause/resume, delete confirmation, detail card, and collapsible `Terminées (N)`.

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

type ReadFlight = (Sender<()>, Receiver<ListOutcome>);

pub(crate) struct AutomationsPanel {
    backend: Option<Backend>,
    online: bool,
    visible: bool,
    dirty: bool,
    unsupported: bool,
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
        *self = Self::default();
    }

    pub(crate) fn bind(&mut self, backend: &Backend) {
        let valid_session = backend.session.starts_with("ses")
            && backend.session.len() > 3
            && !backend.session.starts_with("ses_cn_schedule_")
            && !backend.workspace.is_empty();
        if !valid_session {
            *self = Self::default();
            return;
        }
        if !self.same_scope(backend) {
            *self = Self::default();
            self.backend = Some(backend.clone());
            self.dirty = true;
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
        reads: &crate::platform::reads::Reads,
        wake: &rune::Waker,
    ) -> bool {
        let mut changed = false;

        if let Some((_, rx)) = &self.read
            && let Ok(outcome) = rx.try_recv()
        {
            self.read = None;
            match outcome {
                ListOutcome::Ok(items) => {
                    self.items = items;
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

        if self.visible
            && self.online
            && self.dirty
            && !self.unsupported
            && self.read.is_none()
            && let Some(backend) = self.backend.clone()
        {
            self.dirty = false;
            let (cancel_tx, cancel_rx) = bounded(1);
            let (tx, rx) = bounded(1);
            let gate = reads.clone();
            let wake = wake.clone();
            let workspace = backend.workspace.clone();
            let session = backend.session.clone();
            platform::spawn(async move {
                let Some(_permit) = gate.background(&cancel_rx).await else {
                    return;
                };
                let outcome = automations::list(&backend, &workspace, &session).await;
                if cancel_rx.try_recv().is_err() {
                    let _ = tx.send(outcome).await;
                    wake();
                }
            });
            self.read = Some((cancel_tx, rx));
            changed = true;
        }

        changed
    }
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
                return format!("{h:02}:{min:02}");
            }
            let month = short_month(m, loc);
            return match loc {
                "en" => format!("{month} {d}, {h:02}:{min:02}"),
                "ja" | "zh-Hans" => format!("{m}/{d} {h:02}:{min:02}"),
                _ => format!("{d} {month}, {h:02}:{min:02}"),
            };
        }
    }
    super::status_usage::date::short_local(epoch_ms, loc).unwrap_or_default()
}

#[cfg(not(target_arch = "wasm32"))]
fn short_month(month: i32, loc: &str) -> &'static str {
    let idx = usize::try_from(month.clamp(1, 12) - 1).unwrap_or(0);
    match loc {
        "fr" => [
            "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.",
            "nov.", "déc.",
        ][idx],
        "de" => [
            "Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.",
            "Dez.",
        ][idx],
        "es" => [
            "ene.", "feb.", "mar.", "abr.", "may.", "jun.", "jul.", "ago.", "sept.", "oct.",
            "nov.", "dic.",
        ][idx],
        _ => [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ][idx],
    }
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
    col()
        .key("automation-delete-confirm")
        .full_width()
        .inset_surface()
        .pad(Space::Sm)
        .separate(Space::Xs)
        .role("alertdialog")
        .label(title)
        .description(&message)
        .child(text(title).text_role(TextRole::Button).role("heading"))
        .child(settings::stats::caption(&message))
        .child(
            layout::action_row()
                .child(
                    layout::button(
                        t("settings.providers.actions.close"),
                        false,
                        screen::action(&s.input_scope, |s| {
                            s.status_services.automations.confirm_delete_id = None;
                        }),
                    )
                    .key("automation-delete-cancel"),
                )
                .child(
                    settings::primary_action(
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
