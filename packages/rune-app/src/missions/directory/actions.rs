use super::{Panel, delete_target};
use crate::missions::{calendars, one_time};
use codenomad_client::missions::Template;

impl Panel {
    pub(in crate::missions) fn refresh_calendars(&mut self) {
        self.calendars
            .retry_refresh(&self.backend, &self.reads, &self.wake);
    }

    pub(in crate::missions) fn toggle_calendar_pause(&mut self, id: &str) {
        self.overflow_menu_open = false;
        self.calendars.toggle_pause(id, &self.backend, &self.wake);
    }

    pub(in crate::missions) fn request_calendar_delete(&mut self, id: &str) {
        self.overflow_menu_open = false;
        self.calendars.request_delete(id);
    }

    pub(in crate::missions) fn open_calendar_editor(&mut self, id: &str) {
        self.overflow_menu_open = false;
        self.briefs.close();
        self.calendars.open_editor(id);
        if let Some(mission_id) = self
            .calendars
            .entries
            .iter()
            .find(|entry| entry.id == id)
            .and_then(|entry| entry.current_mission_id())
            .map(str::to_owned)
        {
            self.expanded_missions.insert(mission_id);
        }
    }

    pub(in crate::missions) fn save_calendar_editor(&mut self) {
        if self.briefs.mode.is_some() {
            return;
        }
        self.calendars.save_editor(&self.backend, &self.wake);
    }

    pub(crate) fn confirm_calendar_delete(&mut self, accept: bool) {
        self.calendars
            .confirm_delete(accept, &self.backend, &self.wake);
    }

    pub(in crate::missions) fn open_create_mission(&mut self) {
        self.overflow_menu_open = false;
        self.briefs.close();
        self.one_time
            .open_create(&self.backend, &self.reads, &self.wake);
        (self.wake)();
    }

    pub(in crate::missions) fn open_create_sub_mission(&mut self, parent_id: &str) {
        self.overflow_menu_open = false;
        self.briefs.close();
        self.one_time.open_create_with_parent(
            &self.backend,
            &self.reads,
            &self.wake,
            Some(parent_id.to_owned()),
        );
        (self.wake)();
    }

    pub(in crate::missions) fn schedule_new_mission(&mut self) {
        if self.one_time.busy || self.calendars.unavailable {
            return;
        }
        let Some(draft) = self.one_time.form_mut() else {
            return;
        };
        if draft.calendar.is_some() || draft.uncertain_request.is_some() {
            return;
        }
        if let Some(calendar) = calendars::NewCalendar::new() {
            self.calendars.feedback = None;
            draft.calendar = Some(Box::new(calendar));
            draft.validation_error = None;
        } else {
            draft.validation_error = Some("missions.control.mutation.error");
        }
    }

    pub(in crate::missions) fn unschedule_new_mission(&mut self) {
        if self.one_time.busy || self.calendars.busy_mutation() {
            return;
        }
        let Some(draft) = self.one_time.form_mut() else {
            return;
        };
        let Some(calendar) = draft.calendar.as_mut() else {
            return;
        };
        if calendar.last_request.is_some() {
            return;
        }
        calendar.coordinator.cancel();
        draft.calendar = None;
        draft.validation_error = None;
        self.calendars.feedback = None;
    }

    pub(in crate::missions) fn calendar_criteria_mut(
        &mut self,
    ) -> Option<&mut calendars::ScheduleDraft> {
        if self.calendars.busy_mutation() {
            return None;
        }
        if let Some(draft) = self.one_time.form_mut()
            && let Some(calendar) = draft.calendar.as_mut()
        {
            if calendar.last_request.is_some() {
                return None;
            }
            draft.validation_error = None;
            return Some(&mut calendar.schedule);
        }
        let editor = self.calendars.editor.as_mut()?;
        editor.validation_error = None;
        Some(&mut editor.schedule)
    }

    pub(in crate::missions) fn set_calendar_schedule_picker(
        &mut self,
        picker: Option<calendars::SchedulePicker>,
    ) {
        if self.calendars.busy_mutation() {
            return;
        }
        if let Some(draft) = self.one_time.form_mut()
            && let Some(calendar) = draft.calendar.as_mut()
        {
            if calendar.last_request.is_some() {
                return;
            }
            if picker.is_some() {
                draft.open_picker = None;
                calendar.coordinator.picker_open = false;
            }
            calendar.schedule.open_picker = picker;
            return;
        }
        if let Some(editor) = self.calendars.editor.as_mut() {
            editor.schedule.open_picker = picker;
        }
    }

    pub(in crate::missions) fn coordinator_choice(
        &mut self,
    ) -> Option<&mut calendars::CoordinatorChoice> {
        if self.calendars.busy_mutation() {
            return None;
        }
        let calendar = self.one_time.create_draft_mut()?.calendar.as_mut()?;
        calendar
            .last_request
            .is_none()
            .then_some(&mut calendar.coordinator)
    }

    pub(in crate::missions) fn load_calendar_coordinators(&mut self) {
        if !self.calendars.busy_mutation()
            && let Some(calendar) = self
                .one_time
                .create_draft_mut()
                .and_then(|d| d.calendar.as_mut())
        {
            calendar
                .coordinator
                .load(&self.backend, &self.reads, &self.wake);
        }
    }

    pub(in crate::missions) fn open_edit_mission(&mut self, id: &str) {
        self.overflow_menu_open = false;
        let Some(snap_root) = self
            .detail
            .snapshot
            .as_ref()
            .filter(|s| s.header.root.id == id)
            .map(|s| &s.header.root)
        else {
            return;
        };
        if self
            .summaries
            .iter()
            .find(|row| row.id == id)
            .is_some_and(|row| row.revision > snap_root.revision)
        {
            return;
        }
        let mission_title = snap_root
            .title
            .as_deref()
            .filter(|text| !text.is_empty())
            .unwrap_or(&snap_root.excerpt)
            .to_owned();
        let revision = snap_root.revision.max(1);
        let template = snap_root.template();
        let fetch_obj = snap_root.body("objective").is_none_or(|b| b.characters > 0);
        let notes_known_empty = snap_root.body("notes").is_none_or(|b| b.characters == 0);
        let fetch_notes = !notes_known_empty;
        let project = self
            .project
            .clone()
            .or_else(|| {
                let pid = snap_root.project_id();
                (!pid.is_empty()).then(|| pid.to_owned())
            })
            .unwrap_or_default();
        self.briefs.close();
        self.one_time.open_edit(
            &self.backend,
            &self.reads,
            &self.wake,
            &project,
            id,
            &mission_title,
            revision,
            template,
            fetch_obj,
            fetch_notes,
            false,
        );
        if let Some(one_time::Mode::Edit(draft)) = &mut self.one_time.mode
            && draft.mission_id == id
        {
            draft.populate(snap_root, &self.one_time.prefs);
            self.calendars.feedback = None;
            if draft.coordinator_dedicated && !draft.coordinator.is_empty() {
                let coordinator = draft.coordinator.clone();
                self.one_time
                    .load_edit_coordinator(&self.backend, &self.wake, id, &coordinator);
            }
        }
        (self.wake)();
    }

    pub(in crate::missions) fn reload_edit_mission(&mut self) {
        let mission_id = match &self.one_time.mode {
            Some(one_time::Mode::Edit(draft)) => draft.mission_id.clone(),
            _ => return,
        };
        let revision = self
            .detail
            .snapshot
            .as_ref()
            .filter(|s| s.header.root.id == mission_id)
            .map(|s| s.header.root.revision);
        if let Some(one_time::Mode::Edit(draft)) = &mut self.one_time.mode
            && let Some(snap) = self.detail.snapshot.as_ref()
            && revision.is_some_and(|rev| rev > draft.expected_revision)
        {
            draft.populate(&snap.header.root, &self.one_time.prefs);
        }
        let project = self.project.as_deref().or_else(|| {
            self.detail
                .snapshot
                .as_ref()
                .filter(|s| s.header.root.id == mission_id)
                .map(|s| s.header.root.project_id())
        });
        self.one_time
            .retry_edit_bodies(&self.backend, &self.reads, &self.wake, project, revision);
        if let Some(one_time::Mode::Edit(draft)) = &self.one_time.mode
            && draft.mission_id == mission_id
            && draft.coordinator_dedicated
            && !draft.coordinator.is_empty()
        {
            let coordinator = draft.coordinator.clone();
            self.one_time.load_edit_coordinator(
                &self.backend,
                &self.wake,
                &mission_id,
                &coordinator,
            );
        }
        (self.wake)();
    }

    pub(crate) fn sync_live_prefs(
        &mut self,
        host: Option<&codenomad_client::backend::Backend>,
        prefs: &codenomad_client::missions::MissionPreferencesSnapshot,
    ) {
        if host.is_some_and(|h| h.base == self.backend.base) {
            self.one_time.sync_live_prefs(prefs);
        }
    }

    pub(in crate::missions) fn open_delete_mission(&mut self, id: &str) {
        self.overflow_menu_open = false;
        // A restored selection beyond the loaded rows deletes from its loaded detail alone.
        let Some((revision, mission_title)) = delete_target(&self.summaries, &self.detail, id)
        else {
            return;
        };
        let revision = revision.max(1);
        self.one_time.open_delete(
            &self.backend,
            &self.reads,
            &self.wake,
            id,
            &mission_title,
            revision,
        );
        if !self.confirm_delete
            && self
                .one_time
                .delete_dialog()
                .is_some_and(|draft| draft.mission_id == id)
        {
            self.one_time.submit(&self.backend, &self.wake);
        }
        (self.wake)();
    }

    /// The delete confirmation's answer; `false` closes it. A retry after a failure deletes
    /// the newest revision the directory shows.
    pub(crate) fn decide_delete(&mut self, accept: bool) {
        let Some(mission_id) = self
            .one_time
            .delete_dialog()
            .map(|draft| draft.mission_id.clone())
        else {
            return;
        };
        if accept {
            let current = delete_target(&self.summaries, &self.detail, &mission_id);
            if self.one_time.reconfirm_delete(current) {
                self.one_time.submit(&self.backend, &self.wake);
            }
        } else if !self.one_time.busy {
            self.one_time.close();
        }
        (self.wake)();
    }

    pub(crate) fn delete_dont_ask(&self) -> bool {
        self.one_time
            .delete_dialog()
            .is_some_and(|draft| draft.dont_ask_again)
    }

    pub(crate) fn toggle_delete_dont_ask(&mut self) {
        if let Some(one_time::Mode::Delete(draft)) = &mut self.one_time.mode {
            draft.dont_ask_again = !draft.dont_ask_again;
        }
    }

    pub(in crate::missions) fn open_playbook(&mut self, template: Template, trigger: &str) {
        self.reader.set_return_focus(trigger.to_owned());
        self.reader.open_playbook(template);
        (self.wake)();
    }

    pub(in crate::missions) fn ensure_one_time_catalog(&mut self) {
        self.one_time.ensure_catalog(&self.backend, &self.wake);
    }

    pub(in crate::missions) fn submit_one_time(&mut self) {
        if self.briefs.mode.is_some() || self.calendars.busy_mutation() {
            return;
        }
        if let Some(draft) = self.one_time.create_draft_mut()
            && let Some(calendar) = draft.calendar.as_ref()
        {
            let request = calendar
                .last_request
                .clone()
                .map_or_else(|| calendar.build_request(draft), Ok);
            match request {
                Ok(request) => {
                    let Some(calendar) = draft.calendar.as_mut() else {
                        return;
                    };
                    let check_first = calendar.last_request.replace(request.clone()).is_some();
                    self.calendars.save_new(
                        calendar.calendar_id.clone(),
                        request,
                        check_first,
                        &self.backend,
                        &self.wake,
                    );
                    draft.validation_error = None;
                }
                Err(error) => {
                    draft.validation_error = Some(error);
                    if draft.compare_error() == Some(error) {
                        draft.profiles_open = true;
                        self.ensure_one_time_catalog();
                    }
                }
            }
            return;
        }
        self.one_time.submit(&self.backend, &self.wake);
    }

    pub(in crate::missions) fn reconcile_one_time_creation(&mut self) {
        self.one_time.reconcile_creation(&self.backend, &self.wake);
    }
}
