//! Inline editor for upcoming workflow task steps (`PATCH missions/v3/{mission}/steps/{step}`).
use super::super::{BodyStatus, BodyView, view::Scoped};
use crate::{
    missions::directory::Panel,
    platform,
    strings::{role_label, t},
};
use codenomad_client::{
    Receiver, TryRecvError, Wake,
    backend::Backend,
    bounded,
    history::Result,
    missions::{ContentSelector, Task, TaskStatus, Template, UpdateStepOutcome, UpdateStepRequest},
};
use rune::{El, col, edit::TextEdit};
use rune_theme_codenomad::{
    Space,
    button::Button,
    feedback, form_controls,
    layout::{self, Layout},
    missions::{self as mtheme, CalloutTone},
    selection_controls::{Radio, RadioGroup},
};

/// Only unstarted, non-retired task steps (never sub-Missions) may be edited inline.
pub(super) fn is_step_editable(task: &Task) -> bool {
    !task.is_sub_mission()
        && !task.retired()
        && matches!(task.status, TaskStatus::Blocked | TaskStatus::Ready)
        && task.attempt_id().is_none()
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::missions::reader) enum StepEditError {
    Key(&'static str),
    Message(String),
}

impl StepEditError {
    fn as_str(&self) -> &str {
        match self {
            Self::Key(key) => t(key),
            Self::Message(message) => message.as_str(),
        }
    }
}

pub(in crate::missions) enum StepEditEffect {
    None,
    Saved { mission_id: String, revision: u64 },
    Refresh { mission_id: String },
}

pub(in crate::missions::reader) struct StepEditDraft {
    pub(in crate::missions::reader) mission_id: String,
    pub(in crate::missions::reader) project_id: String,
    pub(in crate::missions::reader) task_key: String,
    pub(super) revision: u64,
    initial_title: String,
    initial_brief: String,
    initial_role: String,
    pub(in crate::missions::reader) title: TextEdit,
    pub(in crate::missions::reader) brief: TextEdit,
    pub(in crate::missions::reader) role: String,
    brief_expected: bool,
    pub(in crate::missions::reader) brief_loaded: bool,
    pub(in crate::missions::reader) brief_failed: bool,
    pub(in crate::missions::reader) saving: bool,
    pub(in crate::missions::reader) error: Option<StepEditError>,
}

struct StepEditFlight {
    generation: u64,
    mission_id: String,
    backend: Backend,
    inbox: Receiver<Result<UpdateStepOutcome>>,
}

#[derive(Default)]
pub(in crate::missions::reader) struct StepEditState {
    pub(in crate::missions::reader) draft: Option<StepEditDraft>,
    flight: Option<StepEditFlight>,
    generation: u64,
    auth_expired: Option<Backend>,
}

impl StepEditState {
    pub(super) fn is_composing(&self) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|d| d.title.is_composing() || d.brief.is_composing())
    }

    pub(super) fn is_editing(&self, mission_id: &str, task_key: &str) -> bool {
        self.draft
            .as_ref()
            .is_some_and(|d| d.mission_id == mission_id && d.task_key == task_key)
    }

    pub(in crate::missions::reader) fn needs_brief(
        &self,
        mission_id: &str,
        task_key: &str,
    ) -> bool {
        self.draft.as_ref().is_some_and(|d| {
            d.mission_id == mission_id
                && d.task_key == task_key
                && d.brief_expected
                && !d.brief_loaded
        })
    }

    pub(super) fn title_mut(&mut self) -> Option<&mut TextEdit> {
        self.draft.as_mut().map(|d| &mut d.title)
    }

    pub(super) fn brief_mut(&mut self) -> Option<&mut TextEdit> {
        self.draft.as_mut().map(|d| &mut d.brief)
    }

    pub(super) fn open(
        &mut self,
        project_id: &str,
        mission_id: &str,
        revision: u64,
        task_key: &str,
        initial_title: &str,
        initial_role: &str,
        brief_expected: bool,
        brief_view: Option<(BodyStatus, Option<String>)>,
    ) {
        self.generation = self.generation.wrapping_add(1);
        let (initial_brief, brief_loaded, brief_failed) = if !brief_expected {
            (String::new(), true, false)
        } else {
            match brief_view {
                Some((BodyStatus::Ready, Some(text))) => (text, true, false),
                Some((BodyStatus::Missing, _)) => (String::new(), true, false),
                Some((BodyStatus::Error | BodyStatus::TooLarge, _)) => (String::new(), false, true),
                _ => (String::new(), false, false),
            }
        };
        let brief = TextEdit::new(&initial_brief);
        self.draft = Some(StepEditDraft {
            mission_id: mission_id.to_owned(),
            project_id: project_id.to_owned(),
            task_key: task_key.to_owned(),
            revision,
            initial_title: initial_title.to_owned(),
            initial_brief,
            initial_role: initial_role.to_owned(),
            title: TextEdit::new(initial_title),
            brief,
            role: initial_role.to_owned(),
            brief_expected,
            brief_loaded,
            brief_failed,
            saving: false,
            error: None,
        });
    }

    pub(in crate::missions::reader) fn sync_brief(&mut self, view: BodyView<'_>) -> bool {
        let Some(draft) = self.draft.as_mut() else {
            return false;
        };
        if !draft.brief_expected || draft.brief_loaded {
            return false;
        }
        match view.status {
            BodyStatus::Ready => {
                let Some(text) = view.text else {
                    return false;
                };
                draft.initial_brief = text.to_owned();
                draft.brief = TextEdit::new(text);
                draft.brief_loaded = true;
                draft.brief_failed = false;
                true
            }
            BodyStatus::Missing => {
                draft.initial_brief.clear();
                draft.brief = TextEdit::new("");
                draft.brief_loaded = true;
                draft.brief_failed = false;
                true
            }
            BodyStatus::Error | BodyStatus::TooLarge => {
                if draft.brief_failed {
                    false
                } else {
                    draft.brief_failed = true;
                    true
                }
            }
            BodyStatus::Loading => {
                if draft.brief_failed {
                    draft.brief_failed = false;
                    true
                } else {
                    false
                }
            }
        }
    }

    pub(in crate::missions::reader) fn cancel(&mut self) {
        if self.draft.take().is_some() {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub(super) fn reset(&mut self) {
        self.draft = None;
        self.flight = None;
        self.generation = self.generation.wrapping_add(1);
    }

    pub(super) fn submit(&mut self, backend: &Backend, wake: &Wake, task_editable: bool) {
        if self.flight.is_some() || !task_editable {
            return;
        }
        let Some(draft) = self.draft.as_mut() else {
            return;
        };
        if !draft.brief_loaded || draft.saving {
            return;
        }
        let title_trimmed = draft.title.text.trim();
        if title_trimmed.is_empty() {
            draft.error = Some(StepEditError::Key("missions.workflow.editStep.emptyTitle"));
            return;
        }
        let title = (title_trimmed != draft.initial_title.trim()).then(|| title_trimmed.to_owned());
        let brief = (draft.brief.text != draft.initial_brief).then(|| draft.brief.text.clone());
        let role = (draft.role != draft.initial_role).then(|| draft.role.clone());
        if title.is_none() && brief.is_none() && role.is_none() {
            return;
        }
        let request = UpdateStepRequest {
            expected_revision: Some(draft.revision),
            title,
            brief,
            role,
        };
        if request.validate().is_err() {
            draft.error = Some(StepEditError::Key("missions.workflow.editStep.failed"));
            return;
        }
        draft.saving = true;
        draft.error = None;
        let mission_id = draft.mission_id.clone();
        let step_key = draft.task_key.clone();
        let generation = self.generation;
        let cmd_backend = backend.clone();
        let wake = wake.clone();
        let (tx, rx) = bounded(1);
        let send_backend = cmd_backend.clone();
        let send_mission = mission_id.clone();
        platform::spawn(async move {
            let result = send_backend
                .update_mission_step(&send_mission, &step_key, &request)
                .await;
            let _ = tx.try_send(result);
            wake();
        });
        self.flight = Some(StepEditFlight {
            generation,
            mission_id,
            backend: cmd_backend,
            inbox: rx,
        });
    }

    pub(super) fn poll(&mut self) -> (bool, StepEditEffect) {
        let Some(flight) = &self.flight else {
            return (false, StepEditEffect::None);
        };
        let outcome = match flight.inbox.try_recv() {
            Ok(res) => Some(res),
            Err(TryRecvError::Closed) => None,
            Err(TryRecvError::Empty) => return (false, StepEditEffect::None),
        };
        let flight = self.flight.take().expect("flight checked");
        let active = flight.generation == self.generation;
        let mut next = StepEditEffect::None;
        match outcome {
            Some(Ok(UpdateStepOutcome::Saved { revision })) => {
                if active {
                    self.draft = None;
                    self.generation = self.generation.wrapping_add(1);
                }
                next = StepEditEffect::Saved {
                    mission_id: flight.mission_id,
                    revision,
                };
            }
            Some(Ok(UpdateStepOutcome::RevisionConflict)) => {
                if active && let Some(draft) = self.draft.as_mut() {
                    draft.saving = false;
                    draft.error = Some(StepEditError::Key("missions.workflow.editStep.conflict"));
                }
                next = StepEditEffect::Refresh {
                    mission_id: flight.mission_id,
                };
            }
            Some(Ok(UpdateStepOutcome::NotEditable { message })) => {
                if active && let Some(draft) = self.draft.as_mut() {
                    draft.saving = false;
                    draft.error = Some(
                        message
                            .map(StepEditError::Message)
                            .unwrap_or(StepEditError::Key("missions.workflow.editStep.locked")),
                    );
                }
                next = StepEditEffect::Refresh {
                    mission_id: flight.mission_id,
                };
            }
            Some(Ok(UpdateStepOutcome::StepNotFound | UpdateStepOutcome::MissionNotFound)) => {
                if active && let Some(draft) = self.draft.as_mut() {
                    draft.saving = false;
                    draft.error = Some(StepEditError::Key("missions.workflow.editStep.notFound"));
                }
                next = StepEditEffect::Refresh {
                    mission_id: flight.mission_id,
                };
            }
            Some(Ok(UpdateStepOutcome::Forbidden)) => {
                if active && let Some(draft) = self.draft.as_mut() {
                    draft.saving = false;
                    draft.error = Some(StepEditError::Key("missions.workflow.editStep.forbidden"));
                }
            }
            Some(Ok(UpdateStepOutcome::AuthExpired)) => {
                self.auth_expired = Some(flight.backend);
                if active && let Some(draft) = self.draft.as_mut() {
                    draft.saving = false;
                    draft.error = Some(StepEditError::Key("missions.workflow.editStep.failed"));
                }
            }
            Some(Ok(UpdateStepOutcome::Invalid { message })) => {
                if active && let Some(draft) = self.draft.as_mut() {
                    draft.saving = false;
                    draft.error = Some(
                        message
                            .map(StepEditError::Message)
                            .unwrap_or(StepEditError::Key("missions.workflow.editStep.failed")),
                    );
                }
            }
            Some(Ok(UpdateStepOutcome::Uncertain)) => {
                if active && let Some(draft) = self.draft.as_mut() {
                    draft.saving = false;
                    draft.error = Some(StepEditError::Key("missions.workflow.editStep.uncertain"));
                }
            }
            Some(Err(_)) | None => {
                if active && let Some(draft) = self.draft.as_mut() {
                    draft.saving = false;
                    draft.error = Some(StepEditError::Key("missions.workflow.editStep.failed"));
                }
            }
        }
        (true, next)
    }

    pub(super) fn take_auth_expired(&mut self) -> Option<Backend> {
        self.auth_expired.take()
    }
}

pub(super) fn render_step_editor<S: 'static>(
    panel: &Panel,
    template: Template,
    task: &Task,
    scoped: &Scoped<S>,
) -> Option<El> {
    let draft = panel.reader.workflow.step_edit.draft.as_ref()?;
    let editable = is_step_editable(task);
    let busy = draft.saving || panel.reader.workflow.step_edit.flight.is_some();
    let fields_disabled = !editable || busy;

    let title_owner = scoped.clone();
    let title_field = form_controls::build_text_input(
        layout::field(&draft.title)
            .label(t("missions.create.title"))
            .disabled(fields_disabled)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = title_owner.get_with_fallback(state);
                panel
                    .and_then(|p| p.reader.workflow.step_edit.title_mut())
                    .unwrap_or(fallback)
            }),
    )
    .key("workflow-step-edit-title");

    let brief_owner = scoped.clone();
    let brief_submit = scoped.clone();
    let brief_field = form_controls::build_textarea(
        layout::hinted_textarea(&draft.brief, t("missions.control.brief"))
            .label(t("missions.control.brief"))
            .disabled(fields_disabled || !draft.brief_loaded)
            .on_edit(move |state: &mut S| {
                let (panel, fallback) = brief_owner.get_with_fallback(state);
                panel
                    .and_then(|p| p.reader.workflow.step_edit.brief_mut())
                    .unwrap_or(fallback)
            })
            .on_submit(move |state: &mut S, _| {
                if let Some(panel) = brief_submit.get(state)
                    && let Some(brief) = panel.reader.workflow.step_edit.brief_mut()
                {
                    brief.insert("\n");
                }
            }),
    )
    .key("workflow-step-edit-brief");

    let mut form = col()
        .key("workflow-step-editor")
        .full_width()
        .separate(Space::Sm)
        .child(mtheme::reader_section_heading(t(
            "missions.workflow.editStep.heading",
        )));

    if !editable {
        form = form.child(mtheme::callout(
            t("missions.workflow.editStep.locked"),
            CalloutTone::Danger,
            "alert",
        ));
    }

    form = form
        .child(mtheme::editor_field_label(t("missions.create.title")))
        .child(title_field)
        .child(mtheme::editor_field_label(t("missions.control.brief")));

    if !draft.brief_loaded && !draft.brief_failed {
        form = form.child(feedback::status_note(t("missions.control.reader.loading")));
    } else if draft.brief_failed {
        let retry_owner = scoped.clone();
        let brief_key = (
            draft.project_id.clone(),
            draft.mission_id.clone(),
            ContentSelector::task(draft.task_key.clone(), "brief"),
        );
        form = form
            .child(mtheme::callout(
                t("missions.workflow.editStep.briefFailed"),
                CalloutTone::Warning,
                "alert",
            ))
            .child(
                Button::secondary(t("missionsPanel.reader.retry"))
                    .key("workflow-step-edit-brief-retry")
                    .on_press_tx(move |state: &mut S, tx| {
                        if let Some(panel) = retry_owner.get(state) {
                            panel.reader.retry(&brief_key);
                            if let Some(d) = panel.reader.workflow.step_edit.draft.as_mut() {
                                d.brief_failed = false;
                            }
                            panel.wake();
                            tx.instant();
                        }
                    })
                    .build(),
            );
    }
    form = form.child(brief_field);

    let role_options = template.allowed_roles();
    if role_options.len() > 1 && role_options.contains(&draft.role.as_str()) {
        let role_owner = scoped.clone();
        let items: Vec<&'static str> = role_options.to_vec();
        let group = RadioGroup::new(
            "workflow-step-edit-role",
            t("missions.workflow.editStep.role"),
        )
        .horizontal()
        .disabled(fields_disabled)
        .items(items.iter().map(|role| {
            Radio::new(*role, role_label(role), *role == draft.role)
                .key(format!("workflow-step-role-{role}"))
        }))
        .on_select_tx(move |state: &mut S, index, _, tx| {
            if let Some(chosen) = items.get(index)
                && let Some(panel) = role_owner.get(state)
                && let Some(d) = panel.reader.workflow.step_edit.draft.as_mut()
            {
                d.role = (*chosen).to_owned();
                d.error = None;
                panel.wake();
                tx.instant();
            }
        })
        .build();
        form = form
            .child(mtheme::editor_field_label(t(
                "missions.workflow.editStep.role",
            )))
            .child(group);
    }

    if let Some(err) = &draft.error {
        form = form.child(
            mtheme::callout(err.as_str(), CalloutTone::Danger, "alert")
                .key("workflow-step-edit-error"),
        );
    }

    let title_trimmed = draft.title.text.trim();
    let changed = title_trimmed != draft.initial_title.trim()
        || draft.brief.text != draft.initial_brief
        || draft.role != draft.initial_role;
    let can_save = editable && draft.brief_loaded && !busy && !title_trimmed.is_empty() && changed;

    let save_owner = scoped.clone();
    let save_mission = draft.mission_id.clone();
    let save_key = draft.task_key.clone();
    let save_btn = Button::primary(t(if busy {
        "missions.control.mutation.pending"
    } else {
        "missions.control.save"
    }))
    .key("workflow-step-edit-save")
    .disabled(!can_save)
    .on_press_tx(move |state: &mut S, tx| {
        if let Some(panel) = save_owner.get(state) {
            let live_editable = panel
                .detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == save_mission)
                .or_else(|| panel.reader.workflow.sub_snapshot(&save_mission))
                .and_then(|s| s.tasks.find_by_key(&save_key))
                .is_some_and(is_step_editable);
            panel
                .reader
                .workflow
                .step_edit
                .submit(&panel.backend, &panel.wake, live_editable);
            panel.wake();
            tx.instant();
        }
    })
    .build();

    let cancel_owner = scoped.clone();
    let cancel_btn = Button::secondary(t("missions.control.cancel"))
        .key("workflow-step-edit-cancel")
        .on_press_tx(move |state: &mut S, tx| {
            if let Some(panel) = cancel_owner.get(state) {
                panel.reader.workflow.step_edit.cancel();
                panel.wake();
                tx.instant();
            }
        })
        .build();

    Some(form.child(mtheme::action_bar().child(save_btn).child(cancel_btn)))
}
