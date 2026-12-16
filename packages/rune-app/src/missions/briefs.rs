use super::{
    detail::CancelToken,
    one_time::{ReadFieldError, read_brief_field},
};
use crate::{
    platform,
    settings::missions::library::{raw_models, save_brief},
};
use codenomad_client::{
    Receiver, Wake,
    backend::Backend,
    bounded,
    missions::{BodyDescriptor, Header, MissionPreferencesSnapshot, request_id},
    settings::missions::{
        MAX_MISSION_MODELS, MissionBrief, MissionPatchOutcome, MissionPreferenceExpectation,
        UserMissionModel, normalize_mission_models, upsert_mission_model_value,
        valid_mission_models,
    },
};
use rune::edit::TextEdit;
use serde_json::Value;
use std::{cell::RefCell, rc::Rc};

#[cfg(test)]
mod tests;

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Editor {
    Create,
    Edit(String),
    Calendar(String),
}

#[derive(Clone, Default)]
pub(super) struct DraftLibrary(Rc<RefCell<Vec<UserMissionModel>>>);

impl DraftLibrary {
    pub fn use_model(&self, model: UserMissionModel) {
        *self.0.borrow_mut() = vec![model];
    }

    fn saved_model(&self, model: UserMissionModel) {
        let mut baselines = self.0.borrow_mut();
        baselines.retain(|baseline| baseline.id != model.id);
        baselines.push(model);
    }

    pub fn latest_name(&self) -> Option<String> {
        self.0.borrow().last().map(|model| model.name.clone())
    }
}

#[derive(Clone)]
pub(super) enum Source {
    Draft(MissionBrief),
    Recorded(Box<Recorded>),
}

#[derive(Clone)]
pub(super) struct Recorded {
    project: String,
    mission: String,
    objective: BodyDescriptor,
    notes: Option<BodyDescriptor>,
    brief: MissionBrief,
}

impl Recorded {
    pub fn from_header(root: &Header) -> Option<Self> {
        Some(Self {
            project: root.project_id().into(),
            mission: root.id.clone(),
            objective: root.body("objective")?.clone(),
            notes: root.body("notes").cloned(),
            brief: MissionBrief {
                objective: String::new(),
                notes: String::new(),
                template: root.template(),
                profiles: root.profiles(),
                task_mode: root.task_mode(),
                start_on_creation: None,
            },
        })
    }

    async fn read_fields(&self, backend: &Backend) -> Result<MissionBrief, ReadFieldError> {
        let mut brief = self.brief.clone();
        brief.objective = read_brief_field(
            backend,
            &self.project,
            &self.mission,
            "objective",
            &self.objective,
        )
        .await?;
        if let Some(notes) = &self.notes {
            brief.notes =
                read_brief_field(backend, &self.project, &self.mission, "notes", notes).await?;
        }
        Ok(brief)
    }

    async fn refreshed(&self, backend: &Backend) -> Result<Self, ReadFieldError> {
        let mut read = backend
            .mission_header(&self.project, &self.mission)
            .map_err(|_| ReadFieldError::Failed)?;
        for _ in 0..64 {
            if let Some(header) = read.read_next().await.map_err(|_| ReadFieldError::Failed)? {
                return Self::from_header(&header.root).ok_or(ReadFieldError::Failed);
            }
        }
        Err(ReadFieldError::Failed)
    }
}

impl Source {
    async fn read(&self, backend: &Backend) -> Result<MissionBrief, &'static str> {
        match self {
            Self::Draft(brief) => Ok(brief.clone()),
            Self::Recorded(record) => {
                let mut current = record.as_ref().clone();
                for attempt in 0..=3 {
                    match current.read_fields(backend).await {
                        Ok(brief) => return Ok(brief),
                        Err(ReadFieldError::Changed) if attempt < 3 => {
                            current = current
                                .refreshed(backend)
                                .await
                                .map_err(|_| "missions.control.reader.unavailable")?;
                        }
                        Err(ReadFieldError::Changed) => {
                            return Err("missions.control.reader.changed");
                        }
                        Err(_) => return Err("missions.control.reader.unavailable"),
                    }
                }
                Err("missions.control.reader.changed")
            }
        }
    }
}

pub(super) struct Save {
    pub name: TextEdit,
    editor: Option<(Editor, DraftLibrary)>,
    source: Source,
    brief: Option<MissionBrief>,
    id: String,
    confirm: Option<String>,
    attempted: Option<(String, Value)>,
}

pub(super) enum Mode {
    Choose(Editor),
    Save(Box<Save>),
}

enum Event {
    Read(Result<Box<Loaded>, &'static str>),
    Saved(String, MissionPatchOutcome),
}

struct Loaded {
    config: Value,
    models: Vec<UserMissionModel>,
    brief: Option<MissionBrief>,
    inherited: Option<MissionPreferenceExpectation>,
}

#[derive(Default)]
pub(super) struct Briefs {
    pub mode: Option<Mode>,
    pub models: Vec<UserMissionModel>,
    pub error: Option<&'static str>,
    config: Option<Value>,
    flight: Option<Receiver<Event>>,
    read_cancel: Option<CancelToken>,
    saving: bool,
    host: Option<Backend>,
    inherited: Option<MissionPreferenceExpectation>,
}

impl Briefs {
    pub fn is_composing(&self) -> bool {
        matches!(&self.mode, Some(Mode::Save(save)) if save.name.is_composing())
    }

    pub fn busy(&self) -> bool {
        self.flight.is_some()
    }

    pub fn saving(&self) -> bool {
        self.saving
    }

    pub fn preferences(&self) -> Option<MissionPreferencesSnapshot> {
        self.config
            .as_ref()
            .map(MissionPreferencesSnapshot::from_ui_config)
    }

    pub fn close(&mut self) {
        if !self.saving {
            let host = self.host.take();
            *self = Self {
                host,
                ..Self::default()
            };
        }
    }

    pub fn close_selected(&mut self) {
        let selected = match &self.mode {
            Some(Mode::Save(save)) => matches!(save.editor, None | Some((Editor::Calendar(_), _))),
            Some(Mode::Choose(Editor::Calendar(_))) => true,
            _ => false,
        };
        if selected {
            if self.saving {
                self.mode = None;
            } else {
                self.close();
            }
        }
    }

    pub(crate) fn bind_host(&mut self, host: Option<&Backend>, owner: &Backend) {
        let host = host.filter(|host| host.base != owner.base);
        let unchanged = match (&self.host, host) {
            (None, None) => true,
            (Some(old), Some(new)) => old.client.same_connection(&new.client),
            _ => false,
        };
        if !unchanged {
            self.close();
            self.host = host.cloned();
        }
    }

    pub fn choose(&mut self, editor: Editor, backend: &Backend, wake: &Wake) {
        if self.mode.is_none() && !self.busy() {
            self.mode = Some(Mode::Choose(editor));
            self.load(backend, wake);
        }
    }

    pub fn begin_save(
        &mut self,
        editor: Option<(Editor, DraftLibrary)>,
        name: &str,
        source: Source,
        backend: &Backend,
        wake: &Wake,
    ) {
        if self.mode.is_some() || self.busy() {
            return;
        }
        let Ok(id) = request_id() else {
            self.error = Some("missions.models.error");
            return;
        };
        let mut units = 0;
        let name: String = name
            .chars()
            .take_while(|ch| {
                units += ch.len_utf16();
                units <= 80
            })
            .collect();
        self.mode = Some(Mode::Save(Box::new(Save {
            name: TextEdit::new(&name),
            editor,
            source,
            brief: None,
            id,
            confirm: None,
            attempted: None,
        })));
        self.load(backend, wake);
    }

    pub fn load(&mut self, backend: &Backend, wake: &Wake) {
        if self.busy() {
            return;
        }
        let source = match &mut self.mode {
            Some(Mode::Save(save)) => {
                save.confirm = None;
                Some(save.source.clone())
            }
            Some(Mode::Choose(_)) => None,
            None => return,
        };
        self.config = None;
        self.inherited = None;
        self.models.clear();
        self.error = None;
        let (out, incoming) = bounded(1);
        let (cancel, signal) = CancelToken::new();
        self.read_cancel = Some(cancel);
        self.flight = Some(incoming);
        let backend = backend.clone();
        let host = self.host.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            if let Some(result) = signal
                .run(load_briefs(&backend, host.as_ref(), source))
                .await
                && !signal.is_cancelled()
                && out.send(Event::Read(result.map(Box::new))).await.is_ok()
            {
                wake();
            }
        });
    }

    pub fn save_state(&self) -> Result<Option<&UserMissionModel>, &'static str> {
        let Some(Mode::Save(save)) = &self.mode else {
            return Err("missions.models.error");
        };
        let name = save.name.text.trim();
        if self.models.iter().any(|model| model.id == save.id) {
            return Err("missions.models.error");
        }
        let baselines = save.editor.as_ref().map(|(_, library)| library.0.borrow());
        if let Some(baseline) = baselines
            .as_ref()
            .and_then(|baselines| baselines.iter().rev().find(|model| model.name == name))
        {
            return self
                .models
                .iter()
                .find(|model| *model == baseline)
                .map(Some)
                .ok_or("missions.models.ambiguousName");
        }
        let mut matches = self.models.iter().filter(|model| model.name == name);
        let existing = matches.next();
        if matches.next().is_some() {
            Err("missions.models.ambiguousName")
        } else if existing.is_none() && self.models.len() >= MAX_MISSION_MODELS {
            Err("missions.models.existingNameRequired")
        } else {
            Ok(existing)
        }
    }

    pub fn ready_to_save(&self) -> bool {
        !self.busy()
            && self.config.is_some()
            && matches!(&self.mode, Some(Mode::Save(save))
                if !save.name.text.trim().is_empty() && !save.name.is_composing())
            && self.save_state().is_ok()
    }

    pub fn confirming(&self) -> Option<&str> {
        let Some(Mode::Save(save)) = &self.mode else {
            return None;
        };
        match self.save_state() {
            Ok(Some(model)) if save.confirm.as_ref() == Some(&model.id) => Some(&model.name),
            _ => None,
        }
    }

    pub fn needs_reload(&self) -> bool {
        self.error.is_some() && self.config.is_none()
    }

    pub fn clear_confirmation(&mut self) {
        if let Some(Mode::Save(save)) = &mut self.mode {
            save.confirm = None;
        }
    }

    pub fn submit(&mut self, backend: &Backend, wake: &Wake) {
        if !self.ready_to_save() {
            return;
        }
        let replace = self
            .save_state()
            .ok()
            .flatten()
            .map(|model| model.id.clone());
        let Some(Mode::Save(save)) = &mut self.mode else {
            return;
        };
        if replace.is_some() && save.confirm != replace {
            save.confirm = replace;
            return;
        }
        let Some(brief) = &save.brief else { return };
        let id = replace.unwrap_or_else(|| save.id.clone());
        let Some(next) = upsert_mission_model_value(&self.models, &id, &save.name.text, brief)
        else {
            self.error = Some("missions.models.error");
            return;
        };
        let expected =
            MissionPreferenceExpectation::from_ui_config(self.config.as_ref(), "missionModels");
        let inheritance = self.host.clone().zip(self.inherited.clone());
        save.attempted = next
            .as_array()
            .and_then(|list| list.last())
            .map(|record| (id.clone(), record.clone()));
        let (out, incoming) = bounded(1);
        self.flight = Some(incoming);
        self.saving = true;
        self.error = None;
        let backend = backend.clone();
        let wake = wake.clone();
        platform::spawn(async move {
            let result = match inheritance {
                Some((host, inherited))
                    if !matches!(
                        host.read_mission_ui_config().await,
                        Ok(current) if MissionPreferenceExpectation::from_ui_config(Some(&current), "missionModels") == inherited
                    ) =>
                {
                    MissionPatchOutcome::Conflict
                }
                _ => save_brief(&backend, expected, &id, next).await,
            };
            if out.send(Event::Saved(id, result)).await.is_ok() {
                wake();
            }
        });
    }

    pub fn poll(&mut self) -> bool {
        let Some(event) = self.flight.as_ref().and_then(|inbox| inbox.try_recv().ok()) else {
            return false;
        };
        self.flight = None;
        self.read_cancel = None;
        self.saving = false;
        match event {
            Event::Read(Ok(loaded)) => {
                let Loaded {
                    config,
                    models,
                    brief,
                    inherited,
                } = *loaded;
                if let Some(Mode::Save(save)) = &self.mode
                    && let Some((id, exact)) = &save.attempted
                    && raw_models(Some(&config))
                        .and_then(Value::as_array)
                        .is_some_and(|rows| rows.contains(exact))
                {
                    let id = id.clone();
                    self.commit(&id, &config);
                    return true;
                }
                self.models = models;
                self.config = Some(config);
                self.inherited = inherited;
                if let Some(Mode::Save(save)) = &mut self.mode {
                    save.brief = brief;
                }
            }
            Event::Read(Err(error)) => self.error = Some(error),
            Event::Saved(id, MissionPatchOutcome::Applied(config)) => self.commit(&id, &config),
            Event::Saved(_, _) if self.mode.is_none() => self.close(),
            Event::Saved(_, outcome) => {
                if !matches!(outcome, MissionPatchOutcome::Failed)
                    && let Some(Mode::Save(save)) = &mut self.mode
                {
                    save.attempted = None;
                }
                self.config = None;
                self.error = Some("missions.models.error");
            }
        }
        true
    }

    fn commit(&mut self, id: &str, config: &Value) {
        if let Some(Mode::Save(save)) = &self.mode
            && let Some((_, library)) = &save.editor
            && let Some(model) = normalize_mission_models(raw_models(Some(config)))
                .into_iter()
                .find(|model| model.id == id)
        {
            library.saved_model(model);
        }
        self.close();
    }
}

async fn load_briefs(
    backend: &Backend,
    host: Option<&Backend>,
    source: Option<Source>,
) -> Result<Loaded, &'static str> {
    let error = "missions.models.error";
    let config = backend.read_mission_ui_config().await.map_err(|_| error)?;
    let remote = raw_models(Some(&config));
    let inherited = match (remote, host) {
        (None, Some(host)) => {
            let current = host.read_mission_ui_config().await.map_err(|_| error)?;
            Some(MissionPreferenceExpectation::from_ui_config(
                Some(&current),
                "missionModels",
            ))
        }
        _ => None,
    };
    let raw = remote.or_else(|| {
        inherited
            .as_ref()
            .and_then(|expected| expected.value.as_ref())
    });
    if !valid_mission_models(raw) {
        return Err(error);
    }
    let models = normalize_mission_models(raw);
    let brief = match source {
        Some(source) => Some(source.read(backend).await?),
        None => None,
    };
    Ok(Loaded {
        config,
        models,
        brief,
        inherited,
    })
}
