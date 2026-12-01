use super::{
    briefs::{Editor, Mode as BriefMode, Recorded, Source},
    directory::Panel,
    one_time::{Mode, default_task_mode, to_settings_template, to_wire_profiles},
};
use codenomad_client::settings::missions::{MissionBrief, mission_defaults_for};
use rune::edit::TextEdit;

impl Panel {
    fn current_brief_editor(&self, target: &Editor) -> bool {
        match (target, &self.one_time.mode) {
            (Editor::Create, Some(Mode::Create(draft))) => {
                !self.one_time.busy && draft.uncertain_request.is_none() && !draft.is_composing()
            }
            (Editor::Edit(id), Some(Mode::Edit(draft))) => {
                !self.one_time.busy
                    && draft.mission_id == *id
                    && draft.bodies_ready
                    && !draft.conflict
                    && !draft.is_composing()
            }
            (Editor::Calendar(id), None) => self.calendars.editor.as_ref().is_some_and(|draft| {
                draft.calendar_id == *id && !draft.is_composing() && !self.calendars.busy_mutation()
            }),
            _ => false,
        }
    }

    pub(super) fn choose_brief(&mut self, editor: Editor) {
        if self.current_brief_editor(&editor) {
            self.briefs.choose(editor, &self.backend, &self.wake);
        }
    }

    pub(super) fn apply_brief(&mut self, id: &str) {
        let Some(BriefMode::Choose(target)) = &self.briefs.mode else {
            return;
        };
        if !self.current_brief_editor(target) {
            return;
        }
        let Some(model) = self
            .briefs
            .models
            .iter()
            .find(|model| model.id == id)
            .cloned()
        else {
            return;
        };
        let Some(prefs) = self.briefs.preferences() else {
            return;
        };
        match (&mut self.one_time.mode, &mut self.calendars.editor) {
            (Some(Mode::Create(draft)), _) => draft.apply_brief(model, &prefs),
            (Some(Mode::Edit(draft)), _) => {
                // This editor changes recorded text; the Mission's playbook and selectors stay pinned.
                draft.objective = TextEdit::new(&model.brief.objective);
                draft.notes = TextEdit::new(&model.brief.notes);
                draft.validation_error = None;
                draft.brief_library.use_model(model);
            }
            (None, Some(draft)) => {
                draft.title = TextEdit::new(&model.configuration_title());
                draft.objective = TextEdit::new(&model.brief.objective);
                draft.notes = TextEdit::new(&model.brief.notes);
                draft.template = model.brief.template;
                draft.profiles = model.brief.profiles.clone().or_else(|| {
                    mission_defaults_for(
                        &prefs.defaults,
                        to_settings_template(draft.template),
                        true,
                    )
                    .as_ref()
                    .and_then(|profiles| to_wire_profiles(draft.template, profiles))
                });
                draft.task_mode = model
                    .brief
                    .task_mode
                    .unwrap_or_else(|| default_task_mode(&prefs, draft.template));
                draft.validation_error = None;
                draft.brief_library.use_model(model);
            }
            _ => return,
        }
        self.briefs.close();
        if matches!(&self.one_time.mode, Some(Mode::Create(draft)) if draft.profiles_open) {
            self.ensure_one_time_catalog();
        }
    }

    pub(super) fn save_editor_brief(&mut self, target: &Editor) {
        if !self.current_brief_editor(target) {
            return;
        }
        let (name, brief, library) = match (&self.one_time.mode, &self.calendars.editor) {
            (Some(Mode::Create(draft)), _) => (
                draft.title.text.as_str(),
                draft.brief(),
                draft.brief_library.clone(),
            ),
            (Some(Mode::Edit(draft)), _) => (
                draft.title.as_str(),
                draft.brief(),
                draft.brief_library.clone(),
            ),
            (None, Some(draft)) => (
                draft.title.text.as_str(),
                MissionBrief {
                    objective: draft.objective.text.clone(),
                    notes: draft.notes.text.clone(),
                    template: draft.template,
                    profiles: draft.profiles.clone(),
                    task_mode: Some(draft.task_mode),
                },
                draft.brief_library.clone(),
            ),
            _ => return,
        };
        if brief.objective.trim().is_empty() {
            return;
        }
        let name = library.latest_name().unwrap_or_else(|| {
            let title = if name.trim().is_empty() {
                brief.objective.lines().next().unwrap_or("")
            } else {
                name
            };
            title.to_owned()
        });
        self.briefs.begin_save(
            Some((target.clone(), library)),
            &name,
            Source::Draft(brief),
            &self.backend,
            &self.wake,
        );
    }

    pub(super) fn recorded_brief(&self, id: &str) -> Option<Recorded> {
        let snapshot = self.detail.snapshot.as_ref()?;
        let root = &snapshot.header.root;
        let current = self
            .summaries
            .iter()
            .find(|row| row.id == id)
            .is_none_or(|summary| root.revision >= summary.revision);
        (root.id == id && current)
            .then(|| Recorded::from_header(root))
            .flatten()
    }

    pub(super) fn save_selected_brief(&mut self, id: &str) {
        if self.selected.as_deref() != Some(id) || self.selected_task.is_some() {
            return;
        }
        let Some(record) = self.recorded_brief(id) else {
            return;
        };
        let root = &self.detail.snapshot.as_ref().unwrap().header.root;
        let title = root.title.as_deref().unwrap_or(&root.excerpt);
        self.overflow_menu_open = false;
        self.briefs.begin_save(
            None,
            title,
            Source::Recorded(Box::new(record)),
            &self.backend,
            &self.wake,
        );
    }

    pub(crate) fn bind_brief_host(&mut self, host: Option<&codenomad_client::backend::Backend>) {
        self.briefs.bind_host(host, &self.backend);
    }
}
