//! Pre-session agent, model, and thinking selection for a project with no active session.
use crate::{
    State, agent_api::Model, backend::Backend, catalog::Project, model_picker::ref_pair, platform,
};
use codenomad_client::{Receiver, Sender, bounded, prompt_catalogue::Named};
use rune::{Tx, edit::TextEdit};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const MAX_CATALOG_RETRIES: u8 = 5;
const MAX_AGENT_RETRIES: u8 = 3;
const BASE_RETRY_SECS: f64 = 1.0;
const AGENT_RETRY_SECS: f64 = 1.5;
const MAX_RETRY_SECS: f64 = 8.0;

#[derive(Clone, Copy)]
pub(super) struct SelectorSource<'a> {
    pub models: &'a [Model],
    pub agents: &'a [Named],
    pub provider_names: &'a BTreeMap<String, String>,
    pub current: Option<&'a Value>,
    pub current_agent: Option<&'a str>,
    pub picker_open: bool,
    pub search: &'a TextEdit,
    pub is_child: bool,
}

impl<'a> SelectorSource<'a> {
    pub(super) fn from_agent(agent: &'a crate::agent::Ui, is_child: bool) -> Self {
        Self {
            models: &agent.models,
            agents: &agent.agents,
            provider_names: &agent.provider_names,
            current: agent.current.as_ref(),
            current_agent: agent.current_agent.as_deref(),
            picker_open: agent.picker,
            search: &agent.search,
            is_child,
        }
    }

    pub(super) fn selectable_agents(&self) -> Vec<&'a Named> {
        let current = self
            .current_agent
            .map(|value| codenomad_client::prompt_catalogue::resolve_agent_id(self.agents, value));
        self.agents
            .iter()
            .filter(|entry| self.is_child || entry.primary || current == Some(entry.id.as_str()))
            .collect()
    }
}

pub(super) fn selector_source(s: &State) -> Option<SelectorSource<'_>> {
    if let Some(agent) = s.agent.as_ref() {
        return Some(SelectorSource::from_agent(
            agent,
            s.active_is_child(Some(agent)),
        ));
    }
    s.no_session_composer_active()
        .then(|| s.composer.pre_session.source())
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CreationSelection {
    pub agent: Option<String>,
    pub model: Option<Value>,
    pub explicit: bool,
    pub model_explicit: bool,
    pub effective_agent: Option<String>,
}

#[derive(Clone)]
struct Scope {
    backend: Backend,
    project: Project,
    directory: String,
}

impl Scope {
    fn matches(&self, other: &Self) -> bool {
        self.backend.base == other.backend.base
            && self.backend.workspace == other.backend.workspace
            && self.backend.client.same_connection(&other.backend.client)
            && codenomad_client::same_server_path(&self.directory, &other.directory)
    }
}

enum Reply {
    Models(u64, Option<Vec<Model>>),
    Agents(u64, Option<Vec<Named>>),
    Providers(u64, BTreeMap<String, String>),
    DefaultModel(u64, Option<Value>),
}

#[derive(Default)]
pub(crate) struct PreSession {
    scope: Option<Scope>,
    pub models: Vec<Model>,
    pub agents: Vec<Named>,
    pub provider_names: BTreeMap<String, String>,
    pub current: Option<Value>,
    pub current_agent: Option<String>,
    default_model: Option<Value>,
    pub picker: bool,
    pub search: TextEdit,
    agent_explicit: bool,
    model_explicit: bool,
    models_loaded: bool,
    agents_loaded: bool,
    providers_loaded: bool,
    default_loaded: bool,
    catalog_error: bool,
    agents_failed: bool,
    reading_models: bool,
    reading_agents: bool,
    reading_providers: bool,
    reading_default: bool,
    trailing_models: bool,
    trailing_agents: bool,
    retry_attempts: u8,
    retry_at: Option<f64>,
    agent_retry_attempts: u8,
    agent_retry_at: Option<f64>,
    generation: u64,
    tx: Option<Sender<Reply>>,
    rx: Option<Receiver<Reply>>,
}

fn active_scope(s: &State) -> Option<Scope> {
    let l = s.screen.launcher()?;
    if l.authentication_required {
        return None;
    }
    let project = l.project.clone()?;
    let mut backend = l.project_backend()?;
    backend.session_directory = Some(project.path.clone());
    Some(Scope {
        directory: project.path.clone(),
        backend,
        project,
    })
}

fn resolve_catalog_reference(models: &[Model], desired: &Value) -> Value {
    let Some((provider, id)) = ref_pair(desired) else {
        return desired.clone();
    };
    if models.iter().any(|model| &model.reference == desired) {
        return desired.clone();
    }
    let desired_variant = desired
        .get("variant")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty());
    if desired_variant.is_none()
        && let Some(base) = models.iter().find(|model| {
            ref_pair(&model.reference) == Some((provider, id))
                && model
                    .reference
                    .get("variant")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
        })
    {
        return base.reference.clone();
    }
    if desired_variant.is_none()
        && let Some(first) = models
            .iter()
            .find(|model| ref_pair(&model.reference) == Some((provider, id)))
    {
        return first.reference.clone();
    }
    desired.clone()
}

impl PreSession {
    pub(super) fn source(&self) -> SelectorSource<'_> {
        SelectorSource {
            models: &self.models,
            agents: &self.agents,
            provider_names: &self.provider_names,
            current: self.current.as_ref(),
            current_agent: self.current_agent.as_deref(),
            picker_open: self.picker,
            search: &self.search,
            is_child: false,
        }
    }

    pub(crate) fn close_picker(&mut self) -> bool {
        let was_open = self.picker;
        self.picker = false;
        self.search = TextEdit::default();
        was_open
    }

    pub(crate) fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        *self = Self {
            generation,
            ..Self::default()
        };
    }

    pub(crate) fn can_open(&self, s: &State) -> bool {
        if !s.no_session_composer_active() || s.pending_auto_session.is_some() {
            return false;
        }
        let Some(l) = s.screen.launcher() else {
            return false;
        };
        let Some(project) = l.project.as_ref() else {
            return false;
        };
        l.connection.is_some()
            && !l.authentication_required
            && !l.pending
            && !l.creation_uncertain
            && l.workspace_stream_online_for(&project.id)
    }

    pub(crate) fn creation_selection(&self, s: &State) -> Option<CreationSelection> {
        if !s.no_session_composer_active() || (!self.agent_explicit && !self.model_explicit) {
            return None;
        }
        let effective_agent = self
            .current_agent
            .as_deref()
            .filter(|id| !id.trim().is_empty())
            .map(|value| {
                codenomad_client::prompt_catalogue::resolve_agent_id(&self.agents, value).to_owned()
            })
            .or_else(|| {
                self.agents
                    .iter()
                    .find(|entry| entry.primary)
                    .map(|entry| entry.id.clone())
            });
        let agent = self
            .agent_explicit
            .then(|| effective_agent.clone())
            .flatten();
        let model = self.current.clone();
        if agent.is_none() && model.is_none() {
            return None;
        }
        Some(CreationSelection {
            agent,
            model,
            explicit: true,
            model_explicit: self.model_explicit,
            effective_agent,
        })
    }

    pub(crate) fn choose_model(&mut self, reference: Value) -> bool {
        if !self.models.iter().any(|model| model.reference == reference) {
            return false;
        }
        self.current = Some(reference);
        self.model_explicit = true;
        self.close_picker();
        true
    }

    pub(crate) fn choose_agent(&mut self, id: String, target_model: Option<Value>) -> bool {
        if !self
            .source()
            .selectable_agents()
            .iter()
            .any(|entry| entry.id == id)
        {
            return false;
        }
        if self.current_agent.as_deref() == Some(id.as_str()) {
            return false;
        }
        self.current_agent = Some(id);
        self.agent_explicit = true;
        if let Some(reference) =
            target_model.filter(|reference| self.models.iter().any(|m| &m.reference == reference))
        {
            self.current = Some(reference);
            self.model_explicit = true;
        } else if !self.model_explicit {
            self.reconcile_defaults();
        }
        true
    }

    fn channel(&mut self) -> Sender<Reply> {
        if let Some(tx) = &self.tx {
            return tx.clone();
        }
        let (tx, rx) = bounded(16);
        self.tx = Some(tx.clone());
        self.rx = Some(rx);
        tx
    }

    fn dispatch_models(&mut self, wake: rune::Waker) {
        let Some(scope) = self.scope.clone() else {
            return;
        };
        if self.reading_models {
            self.trailing_models = true;
            return;
        }
        let tx = self.channel();
        let generation = self.generation;
        self.reading_models = true;
        platform::spawn(async move {
            let models = scope.backend.model_catalog(&scope.directory).await;
            let _ = tx.send(Reply::Models(generation, models)).await;
            wake();
        });
    }

    fn dispatch_agents(&mut self, wake: rune::Waker) {
        let Some(scope) = self.scope.clone() else {
            return;
        };
        if self.reading_agents {
            self.trailing_agents = true;
            return;
        }
        let tx = self.channel();
        let generation = self.generation;
        self.reading_agents = true;
        platform::spawn(async move {
            let agents = scope.backend.prompt_agent_catalog(&scope.directory).await;
            let _ = tx.send(Reply::Agents(generation, agents)).await;
            wake();
        });
    }

    fn dispatch_providers(&mut self, wake: rune::Waker) {
        let Some(scope) = self.scope.clone() else {
            return;
        };
        if self.reading_providers {
            return;
        }
        let tx = self.channel();
        let generation = self.generation;
        self.reading_providers = true;
        platform::spawn(async move {
            let names = scope.backend.provider_names(&scope.directory).await;
            let _ = tx.send(Reply::Providers(generation, names)).await;
            wake();
        });
    }

    fn dispatch_default_model(&mut self, wake: rune::Waker) {
        let Some(scope) = self.scope.clone() else {
            return;
        };
        if self.reading_default {
            return;
        }
        let tx = self.channel();
        let generation = self.generation;
        self.reading_default = true;
        platform::spawn(async move {
            let model = scope
                .backend
                .default_model_only(&scope.project, Some(&scope.directory))
                .await;
            let _ = tx.send(Reply::DefaultModel(generation, model)).await;
            wake();
        });
    }

    pub(super) fn toggle_picker(&mut self, wake: rune::Waker) {
        if self.picker {
            self.close_picker();
        } else {
            self.open_picker(wake);
        }
    }

    pub(super) fn open_picker(&mut self, wake: rune::Waker) {
        self.picker = true;
        self.search = TextEdit::default();
        if !self.providers_loaded || self.provider_names.is_empty() {
            self.dispatch_providers(wake.clone());
        }
        self.retry_attempts = 0;
        self.retry_at = None;
        self.dispatch_models(wake);
    }

    pub(super) fn ensure_models_catalog(&mut self, wake: rune::Waker) {
        if !self.reading_models
            && (self.models.is_empty() || self.catalog_error || !self.models_loaded)
        {
            self.retry_attempts = 0;
            self.retry_at = None;
            self.dispatch_models(wake);
        }
    }

    pub(super) fn request_agents(&mut self, wake: rune::Waker) {
        if !self.reading_agents && (!self.agents_loaded || self.agents.is_empty()) {
            self.dispatch_agents(wake);
        }
    }

    pub(crate) fn models_changed(&mut self, wake: rune::Waker) {
        if self.scope.is_none() {
            return;
        }
        self.providers_loaded = false;
        self.retry_attempts = 0;
        self.retry_at = None;
        self.dispatch_models(wake.clone());
        if self.picker || !self.provider_names.is_empty() {
            self.dispatch_providers(wake);
        }
    }

    pub(crate) fn agents_changed(&mut self, wake: rune::Waker) {
        if self.scope.is_none() {
            return;
        }
        self.agent_retry_attempts = 0;
        self.agent_retry_at = None;
        self.dispatch_agents(wake);
    }

    pub(crate) fn on_reconnect(&mut self, wake: rune::Waker) {
        if self.scope.is_none() {
            return;
        }
        self.retry_attempts = 0;
        self.retry_at = None;
        self.agent_retry_attempts = 0;
        self.agent_retry_at = None;
        if self.catalog_error || !self.models_loaded {
            self.dispatch_models(wake.clone());
        }
        if self.agents_failed || !self.agents_loaded {
            self.dispatch_agents(wake.clone());
        }
        if !self.default_loaded {
            self.dispatch_default_model(wake);
        }
    }

    fn reconcile_defaults(&mut self) {
        if !self.agent_explicit {
            self.current_agent = self
                .agents
                .iter()
                .find(|entry| entry.primary)
                .map(|entry| entry.id.clone());
        }
        if self.model_explicit {
            return;
        }
        let agent_model = self
            .current_agent
            .as_deref()
            .and_then(|id| self.agents.iter().find(|entry| entry.id == id))
            .and_then(|entry| entry.model.as_ref())
            .map(|(provider, id)| json!({ "providerID": provider, "id": id }));
        if let Some(desired) = agent_model.or_else(|| self.default_model.clone()) {
            self.current = Some(resolve_catalog_reference(&self.models, &desired));
        }
    }
}

pub(crate) fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.agent.is_some() {
        if s.composer.pre_session.scope.is_some()
            || s.composer.pre_session.picker
            || s.composer.pre_session.agent_explicit
            || s.composer.pre_session.model_explicit
        {
            s.composer.pre_session.reset();
            return true;
        }
        return false;
    }

    let next_scope = active_scope(s);
    let active = s.no_session_composer_active();
    let stream_online = next_scope.as_ref().is_some_and(|scope| {
        s.screen
            .launcher()
            .is_some_and(|l| l.workspace_stream_online_for(&scope.project.id))
    });
    let mut changed = false;

    if !active {
        changed |= s.composer.pre_session.close_picker();
    }

    match (&s.composer.pre_session.scope, &next_scope) {
        (Some(current), Some(next)) if current.matches(next) => {
            if active && stream_online {
                let wake = s.wake.clone();
                if !s.composer.pre_session.models_loaded
                    && !s.composer.pre_session.reading_models
                    && !s.composer.pre_session.catalog_error
                {
                    s.composer.pre_session.dispatch_models(wake.clone());
                }
                if !s.composer.pre_session.agents_loaded
                    && !s.composer.pre_session.reading_agents
                    && !s.composer.pre_session.agents_failed
                {
                    s.composer.pre_session.dispatch_agents(wake.clone());
                }
                if !s.composer.pre_session.default_loaded && !s.composer.pre_session.reading_default
                {
                    s.composer.pre_session.dispatch_default_model(wake);
                }
            }
        }
        (None, None) => return changed,
        (_, None) => {
            s.composer.pre_session.reset();
            return true;
        }
        (_, Some(next)) => {
            s.composer.pre_session.reset();
            if active {
                s.composer.pre_session.scope = Some(next.clone());
                if stream_online {
                    let wake = s.wake.clone();
                    s.composer.pre_session.dispatch_models(wake.clone());
                    s.composer.pre_session.dispatch_agents(wake.clone());
                    s.composer.pre_session.dispatch_default_model(wake);
                }
                changed = true;
            }
        }
    }

    let mut replies = Vec::new();
    if let Some(rx) = &s.composer.pre_session.rx {
        while let Ok(reply) = rx.try_recv() {
            replies.push(reply);
        }
    }
    let generation = s.composer.pre_session.generation;
    for reply in replies {
        match reply {
            Reply::Models(reply_gen, models) if reply_gen == generation => {
                s.composer.pre_session.reading_models = false;
                if let Some(models) = models {
                    s.composer.pre_session.models = models;
                    s.composer.pre_session.models_loaded = true;
                    s.composer.pre_session.catalog_error = false;
                    s.composer.pre_session.retry_attempts = 0;
                    s.composer.pre_session.retry_at = None;
                    s.composer.pre_session.reconcile_defaults();
                } else {
                    s.composer.pre_session.catalog_error = true;
                }
                changed = true;
            }
            Reply::Agents(reply_gen, agents) if reply_gen == generation => {
                s.composer.pre_session.reading_agents = false;
                if let Some(agents) = agents {
                    s.composer.pre_session.agents = agents;
                    s.composer.pre_session.agents_loaded = true;
                    s.composer.pre_session.agents_failed = false;
                    s.composer.pre_session.agent_retry_attempts = 0;
                    s.composer.pre_session.agent_retry_at = None;
                    s.composer.pre_session.reconcile_defaults();
                } else {
                    s.composer.pre_session.agents_failed = true;
                }
                changed = true;
            }
            Reply::Providers(reply_gen, names) if reply_gen == generation => {
                s.composer.pre_session.reading_providers = false;
                s.composer.pre_session.provider_names = names;
                s.composer.pre_session.providers_loaded = true;
                changed = true;
            }
            Reply::DefaultModel(reply_gen, model) if reply_gen == generation => {
                s.composer.pre_session.reading_default = false;
                s.composer.pre_session.default_loaded = true;
                s.composer.pre_session.default_model = model;
                s.composer.pre_session.reconcile_defaults();
                changed = true;
            }
            _ => {}
        }
    }

    if !active || !stream_online || s.pending_auto_session.is_some() {
        return changed;
    }

    let wake = s.wake.clone();
    if !s.composer.pre_session.reading_models
        && std::mem::take(&mut s.composer.pre_session.trailing_models)
    {
        s.composer.pre_session.dispatch_models(wake.clone());
    }
    if !s.composer.pre_session.reading_agents
        && std::mem::take(&mut s.composer.pre_session.trailing_agents)
    {
        s.composer.pre_session.dispatch_agents(wake.clone());
    }

    // Bounded recovery retries on transient catalog or agent read failure.
    if s.composer.pre_session.catalog_error
        && !s.composer.pre_session.reading_models
        && s.composer.pre_session.retry_attempts < MAX_CATALOG_RETRIES
    {
        let delay = (BASE_RETRY_SECS
            * (1u32 << s.composer.pre_session.retry_attempts.min(3)) as f64)
            .min(MAX_RETRY_SECS);
        let retry_at = *s.composer.pre_session.retry_at.get_or_insert(now + delay);
        if now < retry_at {
            tx.wake_at(retry_at);
        } else {
            s.composer.pre_session.retry_at = None;
            s.composer.pre_session.retry_attempts =
                s.composer.pre_session.retry_attempts.saturating_add(1);
            s.composer.pre_session.dispatch_models(wake.clone());
        }
    }
    if s.composer.pre_session.agents_failed
        && !s.composer.pre_session.reading_agents
        && s.composer.pre_session.agent_retry_attempts < MAX_AGENT_RETRIES
    {
        let retry_at = *s
            .composer
            .pre_session
            .agent_retry_at
            .get_or_insert(now + AGENT_RETRY_SECS);
        if now < retry_at {
            tx.wake_at(retry_at);
        } else {
            s.composer.pre_session.agent_retry_at = None;
            s.composer.pre_session.agent_retry_attempts = s
                .composer
                .pre_session
                .agent_retry_attempts
                .saturating_add(1);
            s.composer.pre_session.dispatch_agents(wake);
        }
    }

    changed
}
