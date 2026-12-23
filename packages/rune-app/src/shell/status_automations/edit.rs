//! State of the dialog that edits a prompt automation.

use super::{AutomationsPanel, model::resolve_error_message, requests};
use crate::strings::t;
use codenomad_client::{
    Receiver,
    automations::{AutomationDraft, EditOutcome, ScheduleKind, SessionAutomation},
};
use rune::{Tx, edit::TextEdit};

pub(super) const NAME_KEY: &str = "automation-edit-name";
const NAME_FOCUS: &str = "automation-edit-name/value/input";

pub(super) struct EditForm {
    /// The automation as the dialog found it: the save is refused if OpenCode holds something else.
    pub(super) before: SessionAutomation,
    pub(super) name: TextEdit,
    pub(super) kind: ScheduleKind,
    pub(super) schedule: TextEdit,
    pub(super) prompt: TextEdit,
    pub(super) expires: TextEdit,
    flight: Option<Receiver<EditOutcome>>,
    /// It changed elsewhere: this form can no longer be saved.
    stale: bool,
    pub(super) error: Option<String>,
}

impl EditForm {
    pub(super) fn new(before: &SessionAutomation) -> Option<Self> {
        let draft = before.draft()?;
        let mut name = TextEdit::new(&draft.name);
        name.focused = true;
        Some(Self {
            before: before.clone(),
            name,
            kind: draft.kind,
            schedule: TextEdit::new(&draft.schedule),
            prompt: TextEdit::new(&draft.prompt),
            expires: TextEdit::new(&draft.expires),
            flight: None,
            stale: false,
            error: None,
        })
    }

    pub(super) fn draft(&self) -> AutomationDraft {
        AutomationDraft {
            name: self.name.text.clone(),
            kind: self.kind,
            schedule: self.schedule.text.clone(),
            prompt: self.prompt.text.clone(),
            expires: self.expires.text.clone(),
        }
    }

    pub(super) fn saving(&self) -> bool {
        self.flight.is_some()
    }

    pub(super) fn can_save(&self) -> bool {
        !self.saving()
            && !self.stale
            && [&self.name, &self.schedule, &self.prompt]
                .iter()
                .all(|field| !field.text.trim().is_empty())
    }

    pub(super) fn is_composing(&self) -> bool {
        [&self.name, &self.schedule, &self.prompt, &self.expires]
            .iter()
            .any(|field| field.is_composing())
    }
}

impl AutomationsPanel {
    pub(crate) fn open_edit(&mut self, id: &str, tx: &mut Tx) {
        if !self.online || !self.can_edit || self.is_busy(id) {
            return;
        }
        let Some(form) = self
            .items
            .iter()
            .find(|item| item.id == id)
            .and_then(EditForm::new)
        else {
            return;
        };
        self.confirm_delete_id = None;
        self.confirm_delete_done = false;
        self.error = None;
        self.edit = Some(Box::new(form));
        tx.focus_when_shown(NAME_FOCUS, true);
        tx.instant();
    }

    /// Closes the dialog, unless a save is in flight. `false` when it is not open.
    pub(crate) fn close_edit(&mut self, tx: &mut Tx) -> bool {
        let Some(form) = &self.edit else {
            return false;
        };
        if !form.saving() {
            tx.return_focus(
                format!("automation-edit-{}", form.before.id),
                tx.focus_visible(),
            );
            self.edit = None;
            tx.instant();
        }
        true
    }

    pub(crate) fn save_edit(&mut self, wake: &rune::Waker, tx: &mut Tx) {
        if !self.online {
            return;
        }
        let Some(backend) = self.backend.clone() else {
            return;
        };
        let Some(form) = &mut self.edit else {
            return;
        };
        if !form.can_save() {
            return;
        }
        let after = form.draft();
        if form.before.draft().as_ref() == Some(&after) {
            self.close_edit(tx);
            return;
        }
        form.error = None;
        form.flight = Some(requests::spawn_edit(
            backend,
            form.before.clone(),
            after,
            wake,
        ));
    }

    pub(super) fn poll_edit(&mut self, tx: &mut Tx) -> bool {
        let Some(outcome) = self
            .edit
            .as_ref()
            .and_then(|form| form.flight.as_ref())
            .and_then(|flight| flight.try_recv().ok())
        else {
            return false;
        };
        self.apply_edit_outcome(outcome, tx);
        true
    }

    pub(super) fn apply_edit_outcome(&mut self, outcome: EditOutcome, tx: &mut Tx) {
        let Some(form) = &mut self.edit else {
            return;
        };
        form.flight = None;
        match outcome {
            EditOutcome::Saved(updated) => {
                if let Some(fresh) = updated
                    && let Some(slot) = self.items.iter_mut().find(|item| item.id == fresh.id)
                {
                    *slot = *fresh;
                }
                self.close_edit(tx);
                self.refresh_after_mutation();
            }
            EditOutcome::Changed => {
                form.stale = true;
                form.error = Some(t("instanceShell.automations.edit.changed").to_owned());
                self.refresh_after_mutation();
            }
            EditOutcome::Failed { message, upstream } => {
                form.error = Some(resolve_error_message(message, upstream));
            }
        }
    }
}
