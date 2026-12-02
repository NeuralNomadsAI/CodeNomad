use super::{Entry, MAX_ENTRIES, Project, scope};
use crate::{Phase, State, backend::Backend, platform};
use codenomad_client::{Receiver, Sender, bounded, prompt_history};
use rune::edit::TextEdit;
use std::collections::{BTreeMap, HashMap, VecDeque};

type AgentModelMap = BTreeMap<String, (String, String)>;
type ReadPayload = (Vec<String>, AgentModelMap);

const MAX_CACHED_PROJECTS: usize = 128;

enum Job {
    Read(Backend, Project),
    Append(Backend, Project, String),
    SetAgentModel(Backend, Project, String, String, String),
}

#[derive(Default)]
struct FailedWrites(VecDeque<(Project, prompt_history::Document)>);

impl FailedWrites {
    fn take(&mut self, key: &Project) -> Option<prompt_history::Document> {
        let index = self.0.iter().position(|(project, _)| project == key)?;
        self.0.remove(index).map(|(_, document)| document)
    }

    fn store(&mut self, key: Project, document: prompt_history::Document) {
        // A failed PUT remains local until the next explicit submission.
        if self.0.len() == 16 {
            self.0.pop_front();
        }
        self.0.push_back((key, document));
    }

    async fn load_or_read(
        &mut self,
        backend: &Backend,
        key: &Project,
    ) -> Option<prompt_history::Document> {
        match self.take(key) {
            Some(document) => Some(document),
            None => prompt_history::read_document(backend).await.ok(),
        }
    }

    async fn append(&mut self, backend: &Backend, key: Project, text: String) {
        let Some(mut document) = self.load_or_read(backend, &key).await else {
            return;
        };
        document.prepend(text);
        if document.write(backend).await.is_err() {
            self.store(key, document);
        }
    }

    async fn set_agent_model(
        &mut self,
        backend: &Backend,
        key: Project,
        agent: String,
        provider_id: String,
        model_id: String,
    ) {
        let Some(mut document) = self.load_or_read(backend, &key).await else {
            return;
        };
        if !document.set_agent_model(agent, provider_id, model_id) {
            return;
        }
        if document.write(backend).await.is_err() {
            self.store(key, document);
        }
    }
}

#[derive(Default)]
pub(super) struct Storage {
    pipe: Option<(Sender<Job>, Receiver<(Project, Option<ReadPayload>)>)>,
    last_binding: Option<(Project, Backend)>,
    loading: Vec<Project>,
    loaded: VecDeque<Project>,
    agent_models: HashMap<Project, AgentModelMap>,
    agent_models_order: VecDeque<Project>,
    pending_receipts: VecDeque<(String, Backend, Project, String)>,
    model_picks: Vec<ModelPick>,
}

struct ModelPick {
    project: Project,
    session: String,
    input_scope: std::rc::Rc<()>,
    backend: Option<Backend>,
    settings_owner: Option<crate::settings::ServerOwner>,
    provider_id: String,
    model_id: String,
    agent_id: Option<String>,
    result: Option<Receiver<bool>>,
}

impl Storage {
    fn enqueue(&mut self, job: Job, wake: codenomad_client::Wake) -> bool {
        let (out, _) = self.pipe.get_or_insert_with(|| {
            let (out, jobs) = bounded(16);
            let (results, read) = bounded(16);
            platform::spawn(async move {
                let mut failed = FailedWrites::default();
                while let Ok(job) = jobs.recv().await {
                    match job {
                        Job::Read(backend, project) => {
                            let payload = prompt_history::read_document(&backend)
                                .await
                                .ok()
                                .map(|doc| (doc.history().to_vec(), doc.agent_models()));
                            if results.send((project, payload)).await.is_err() {
                                return;
                            }
                            wake();
                        }
                        Job::Append(backend, project, text) => {
                            failed.append(&backend, project, text).await;
                        }
                        Job::SetAgentModel(backend, project, agent, provider_id, model_id) => {
                            failed
                                .set_agent_model(&backend, project, agent, provider_id, model_id)
                                .await;
                        }
                    }
                }
            });
            (out, read)
        });
        out.try_send(job).is_ok()
    }

    fn mark_loaded(&mut self, project: Project) {
        if let Some(pos) = self.loaded.iter().position(|p| p == &project) {
            self.loaded.remove(pos);
        }
        while self.loaded.len() >= MAX_CACHED_PROJECTS {
            if let Some(evicted) = self.loaded.pop_front() {
                self.agent_models.remove(&evicted);
                self.agent_models_order.retain(|p| p != &evicted);
            }
        }
        self.loaded.push_back(project);
    }

    fn touch_loaded(&mut self, project: &Project) -> bool {
        if let Some(pos) = self.loaded.iter().position(|p| p == project) {
            if let Some(entry) = self.loaded.remove(pos) {
                self.loaded.push_back(entry);
            }
            if let Some(pos) = self.agent_models_order.iter().position(|p| p == project)
                && let Some(entry) = self.agent_models_order.remove(pos)
            {
                self.agent_models_order.push_back(entry);
            }
            true
        } else {
            false
        }
    }

    fn agent_models_slot(&mut self, project: Project) -> &mut AgentModelMap {
        if let Some(pos) = self.agent_models_order.iter().position(|p| p == &project) {
            self.agent_models_order.remove(pos);
        } else {
            while self.agent_models.len() >= MAX_CACHED_PROJECTS {
                if let Some(evicted) = self.agent_models_order.pop_front() {
                    self.agent_models.remove(&evicted);
                    self.loaded.retain(|p| p != &evicted);
                } else {
                    break;
                }
            }
        }
        self.agent_models_order.push_back(project.clone());
        self.agent_models.entry(project).or_default()
    }
}

fn connect(s: &mut State) {
    let Some((project, _, _)) = scope(s) else {
        return;
    };
    let Some(backend) = s.composer.picker.backend() else {
        return;
    };
    let storage = &mut s.prompt_history.persistence;
    if backend.session_directory.is_some()
        && !storage.loading.contains(&project)
        && !storage.touch_loaded(&project)
        && !storage.last_binding.as_ref().is_some_and(|(p, b)| {
            *p == project
                && b.session_directory == backend.session_directory
                && b.client.same_connection(&backend.client)
        })
        && storage.enqueue(Job::Read(backend.clone(), project.clone()), s.wake.clone())
    {
        storage.last_binding = Some((project.clone(), backend.clone()));
        storage.loading.push(project);
    }
}

pub(super) fn append(s: &mut State, text: &str) {
    if text.is_empty() || text.len() > prompt_history::MAX_WRITE_BYTES {
        return;
    }
    connect(s);
    let Some((project, _, _)) = scope(s) else {
        return;
    };
    let Some(backend) = s.composer.picker.backend() else {
        return;
    };
    if backend.session_directory.is_some() {
        // The picker is bound to the active conversation, unlike host Preferences.
        s.prompt_history.persistence.enqueue(
            Job::Append(backend.clone(), project, text.into()),
            s.wake.clone(),
        );
    }
}

pub(super) fn defer_until_receipt(s: &mut State, id: &str, text: &str) {
    if text.is_empty() || text.len() > prompt_history::MAX_WRITE_BYTES {
        return;
    }
    let Some((project, _, _)) = scope(s) else {
        return;
    };
    let Some(backend) = s
        .composer
        .picker
        .backend()
        .filter(|backend| backend.session_directory.is_some())
    else {
        return;
    };
    let pending = &mut s.prompt_history.persistence.pending_receipts;
    if pending.len() >= 24 {
        pending.pop_front();
    }
    pending.push_back((id.to_owned(), backend.clone(), project, text.to_owned()));
}

pub(super) fn settle_recall(s: &mut State, id: &str) {
    let storage = &mut s.prompt_history.persistence;
    let Some(index) = storage
        .pending_receipts
        .iter()
        .position(|(attempt, ..)| attempt == id)
    else {
        return;
    };
    if let Some((_, backend, project, text)) = storage.pending_receipts.remove(index) {
        storage.enqueue(Job::Append(backend, project, text), s.wake.clone());
    }
}

pub(crate) fn agent_model_selection(s: &State, agent_id: &str) -> Option<(String, String)> {
    if agent_id.is_empty() {
        return None;
    }
    let (project, _, _) = scope(s)?;
    s.prompt_history
        .persistence
        .agent_models
        .get(&project)?
        .get(agent_id)
        .cloned()
}

fn set_agent_model_selection(s: &mut State, pick: &ModelPick, agent_id: String) {
    let (provider_id, model_id) = (&pick.provider_id, &pick.model_id);
    if agent_id.is_empty() || provider_id.is_empty() || model_id.is_empty() {
        return;
    }
    let next = (provider_id.clone(), model_id.clone());
    let entry = s
        .prompt_history
        .persistence
        .agent_models_slot(pick.project.clone());
    if entry.get(&agent_id) == Some(&next) {
        return;
    }
    entry.insert(agent_id.clone(), next);
    if let Some(backend) = pick.backend.as_ref().filter(|backend| {
        backend.session_directory.is_some()
            && crate::settings::ServerOwner::backend_verified(backend)
    }) {
        s.prompt_history.persistence.enqueue(
            Job::SetAgentModel(
                backend.clone(),
                pick.project.clone(),
                agent_id,
                provider_id.clone(),
                model_id.clone(),
            ),
            s.wake.clone(),
        );
    }
}

pub(crate) fn remember_model_pick(
    s: &mut State,
    provider_id: &str,
    model_id: &str,
    agent_id: Option<String>,
    result: Receiver<bool>,
) {
    if let Some((project, _, session)) = scope(s) {
        let backend = s.composer.picker.backend().cloned();
        let settings_owner = crate::settings::bound_backend(s)
            .as_ref()
            .map(crate::settings::ServerOwner::from_backend);
        s.prompt_history.persistence.model_picks.push(ModelPick {
            project,
            session,
            input_scope: s.input_scope.clone(),
            backend,
            settings_owner,
            provider_id: provider_id.into(),
            model_id: model_id.into(),
            agent_id,
            result: Some(result),
        });
    }
}

pub(crate) fn remember_confirmed_model_picks(s: &mut State) -> bool {
    let active = scope(s);
    let picks = &mut s.prompt_history.persistence.model_picks;
    picks.retain(|pick| {
        pick.result
            .as_ref()
            .is_none_or(|result| !result.is_closed() || !result.is_empty())
    });
    let waiting = active.as_ref().is_some_and(|(project, _, session)| {
        picks.iter().any(|pick| {
            &pick.project == project
                && &pick.session == session
                && pick.result.as_ref().is_some_and(Receiver::is_empty)
        })
    });
    let mut changed = s
        .agent
        .as_mut()
        .is_some_and(|agent| agent.observe_departed_model_pick(waiting));
    if picks.is_empty() {
        return changed;
    }
    let settings = crate::settings::bound_backend(s);
    let launcher = s.screen.launcher().and_then(|l| l.connection.clone());
    let awaiting_refresh = s
        .agent
        .as_ref()
        .is_some_and(crate::agent::Ui::model_pick_pending);
    while let Some(index) = s
        .prompt_history
        .persistence
        .model_picks
        .iter()
        .position(|pick| {
            if awaiting_refresh
                && active.as_ref().is_some_and(|(project, _, session)| {
                    &pick.project == project && &pick.session == session
                })
            {
                return false;
            }
            if let Some(result) = &pick.result {
                !result.is_empty()
            } else {
                settings_match(pick, settings.as_ref(), launcher.as_ref())
            }
        })
    {
        let mut pick = s.prompt_history.persistence.model_picks.remove(index);
        if pick
            .result
            .take()
            .is_some_and(|result| result.try_recv() != Ok(true))
        {
            continue;
        }
        if !s.current_scope(&pick.input_scope)
            && active.as_ref().is_some_and(|(project, _, session)| {
                &pick.project == project && &pick.session == session
            })
            && let Some(agent) = s.agent.as_mut()
        {
            agent.observe_departed_model_pick(true);
            changed |= agent.observe_departed_model_pick(false);
        }
        if let Some(agent_id) = pick.agent_id.take() {
            set_agent_model_selection(s, &pick, agent_id);
        }
        if settings_match(&pick, settings.as_ref(), launcher.as_ref()) {
            crate::settings::add_recent_model(s, &pick.provider_id, &pick.model_id);
            changed = true;
        } else if pick.settings_owner.is_some() {
            // The state document follows the selected server; never send this choice to another one.
            if s.prompt_history.persistence.model_picks.len() >= 64 {
                if let Some(old) = s
                    .prompt_history
                    .persistence
                    .model_picks
                    .iter()
                    .position(|p| p.result.is_none())
                {
                    s.prompt_history.persistence.model_picks.remove(old);
                } else {
                    continue;
                }
            }
            s.prompt_history.persistence.model_picks.push(pick);
        }
    }
    changed
}

fn settings_match(
    pick: &ModelPick,
    settings: Option<&Backend>,
    launcher: Option<&Backend>,
) -> bool {
    match (pick.settings_owner.as_ref(), settings) {
        (Some(owner), Some(backend)) => {
            owner.verified_for_write(backend)
                && launcher.is_none_or(|connection| owner.same_backend_server(connection))
        }
        (None, None) => true,
        _ => false,
    }
}

#[cfg(test)]
pub(crate) fn fixture_agent_model_selection(
    s: &mut State,
    agent_id: &str,
    provider_id: &str,
    model_id: &str,
) {
    if let Some((project, _, _)) = scope(s) {
        s.prompt_history
            .persistence
            .agent_models_slot(project)
            .insert(
                agent_id.to_owned(),
                (provider_id.to_owned(), model_id.to_owned()),
            );
    }
}

pub(crate) fn poll(s: &mut State) -> bool {
    let mut changed = remember_confirmed_model_picks(s);
    if (s.draft.focused
        || s.composer.agent_picker.is_some()
        || s.agent.as_ref().is_some_and(|a| a.picker))
        && !s.screen.is_launcher()
        && matches!(s.phase, Phase::Ready | Phase::Streaming)
        // Activity can make a rebinding conversation Ready before its window arrives.
        && s.reader.as_ref().is_none_or(|reader| reader.has_visible_window())
    {
        connect(s);
    }
    let history = &mut s.prompt_history;
    while let Some((project, payload)) = history
        .persistence
        .pipe
        .as_ref()
        .and_then(|(_, read)| read.try_recv().ok())
    {
        history.persistence.loading.retain(|p| p != &project);
        let Some((texts, agent_models)) = payload else {
            continue;
        };
        history.persistence.mark_loaded(project.clone());
        let slot = history.persistence.agent_models_slot(project.clone());
        for (agent, model) in agent_models {
            slot.entry(agent).or_insert(model);
        }
        let available = MAX_ENTRIES.saturating_sub(history.count(&project));
        for resolved in texts
            .into_iter()
            .filter(|text| !text.is_empty())
            .take(available)
        {
            if history.full(resolved.len()) {
                break;
            }
            history.bytes += resolved.len();
            history.oldest -= 1;
            history.entries.push_back(Entry {
                project: project.clone(),
                origin: None,
                edit: TextEdit::default(),
                draft: Default::default(),
                bytes: resolved.len(),
                resolved,
                slash: None,
                id: history.oldest,
            });
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn ba106_settled_recall_uses_the_original_project_even_after_leaving_it() {
        let mut s = crate::init();
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.session_directory = Some("/original".into());
        s.composer.picker.bind(backend);
        let (jobs, worker) = bounded(1);
        let (_results, read) = bounded(1);
        s.prompt_history.persistence.pipe = Some((jobs, read));
        defer_until_receipt(&mut s, "msg_attempt", "/review changes");
        assert!(worker.is_empty());
        s.composer.picker = Default::default();
        settle_recall(&mut s, "msg_attempt");
        assert!(
            matches!(worker.try_recv(), Ok(Job::Append(backend, _, text))
            if backend.session_directory.as_deref() == Some("/original") && text == "/review changes")
        );
        settle_recall(&mut s, "msg_attempt");
        assert!(worker.is_empty());
    }

    #[test]
    fn a_failed_put_keeps_the_modified_document_for_the_next_submission() {
        use crate::files::test_http::Http;
        use serde_json::json;

        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session_directory = Some("/fixture/linked checkout".into());
            let key = Project::Direct(
                backend.base.clone(),
                backend.session_directory.clone().unwrap(),
            );
            let models = json!({"build":{"providerId":"fixture","modelId":"model"}});
            let (idle, after_idle) = bounded(1);
            let exchange = tokio::spawn(async move {
                let get = http.accept().await;
                assert_eq!(
                    get.header.lines().next().unwrap(),
                    "GET /api/storage/instances/%2Ffixture%2Flinked%20checkout HTTP/1.1"
                );
                get.reply(
                    200,
                    json!({ "messageHistory":["old"], "agentModelSelections":models }),
                )
                .await;
                let first = http.accept().await;
                assert!(
                    first
                        .header
                        .starts_with("PUT /api/storage/instances/%2Ffixture%2Flinked%20checkout ")
                );
                assert_eq!(
                    first.body,
                    json!({"messageHistory":["first","old"], "agentModelSelections":models})
                );
                first.reply(503, json!({})).await;
                http.quiet().await;
                idle.send(()).await.unwrap();
                let second = http.accept().await;
                assert!(
                    second
                        .header
                        .starts_with("PUT /api/storage/instances/%2Ffixture%2Flinked%20checkout ")
                );
                assert_eq!(
                    second.body,
                    json!({"messageHistory":["second","first","old"], "agentModelSelections":models})
                );
                second.reply(204, json!({})).await;
            });
            let mut failed = FailedWrites::default();
            failed.append(&backend, key.clone(), "first".into()).await;
            assert_eq!(failed.0.len(), 1);
            after_idle.recv().await.unwrap();
            failed.append(&backend, key, "second".into()).await;
            assert!(failed.0.is_empty());
            exchange.await.unwrap();
        });
    }

    #[test]
    fn reopened_history_is_older_than_local_attempts_and_scoped_to_its_project() {
        let mut s = crate::init();
        s.draft = TextEdit::new("retained draft");
        assert!(super::super::record(&mut s, "local".into(), false));
        let (jobs, _worker) = bounded(1);
        let (results, read) = bounded(2);
        s.prompt_history.persistence.pipe = Some((jobs, read));
        results
            .try_send((
                Project::Direct("different".into(), "project".into()),
                Some((vec!["foreign".into()], BTreeMap::new())),
            ))
            .unwrap();
        results
            .try_send((
                Project::Unbound,
                Some((
                    (0..100).map(|n| format!("stored {n}")).collect(),
                    BTreeMap::new(),
                )),
            ))
            .unwrap();
        assert!(poll(&mut s));
        assert_eq!(s.prompt_history.count(&Project::Unbound), 100);
        let mut rt = Runtime::new(s, crate::view, (800.0, 600.0), Env::new(false, 1.0));
        rt.update(|s, tx| {
            assert!(super::super::step(s, true, true, tx));
            assert_eq!(s.draft.text, "retained draft");
            assert!(super::super::step(s, true, true, tx));
            assert_eq!(s.draft.text, "stored 0");
            super::super::restore(s);
            assert_eq!(s.draft.text, "retained draft");
        });
    }

    #[test]
    fn loaded_deduplicates_and_caps_projects_with_lru_eviction() {
        let mut storage = Storage::default();
        let project = |i: usize| Project::Direct("http://127.0.0.1:9/".into(), format!("/ws-{i}"));

        // Deduplicates repeated marks for the same project without growing `loaded`.
        storage.mark_loaded(project(0));
        storage.mark_loaded(project(0));
        assert_eq!(storage.loaded.len(), 1);

        // Fill up to MAX_CACHED_PROJECTS (128) projects with agent models.
        for i in 0..MAX_CACHED_PROJECTS {
            let p = project(i);
            storage.mark_loaded(p.clone());
            storage
                .agent_models_slot(p)
                .insert("build".into(), ("prov".into(), format!("model-{i}")));
        }
        assert_eq!(storage.loaded.len(), MAX_CACHED_PROJECTS);
        assert_eq!(storage.agent_models.len(), MAX_CACHED_PROJECTS);

        // Touching project(0) via `touch_loaded` alone protects its order in both `loaded`
        // and `agent_models_order`, making project(1) the least recently used.
        assert!(storage.touch_loaded(&project(0)));

        // Adding project(128) via `agent_models_slot` evicts LRU project(1) from both
        // `agent_models` and `loaded` while retaining touched project(0).
        let newest = project(MAX_CACHED_PROJECTS);
        storage
            .agent_models_slot(newest.clone())
            .insert("build".into(), ("prov".into(), "model-newest".into()));
        assert_eq!(storage.agent_models.len(), MAX_CACHED_PROJECTS);
        assert_eq!(storage.loaded.len(), MAX_CACHED_PROJECTS - 1);
        assert!(!storage.loaded.contains(&project(1)));
        assert!(!storage.agent_models.contains_key(&project(1)));
        assert!(!storage.touch_loaded(&project(1)));
        assert!(storage.loaded.contains(&project(0)));
        assert!(storage.agent_models.contains_key(&project(0)));
        assert!(storage.agent_models.contains_key(&newest));

        // Marking `newest` loaded fills the freed slot, and adding one more project via
        // `mark_loaded` evicts the next LRU project(2) from both `loaded` and `agent_models`.
        storage.mark_loaded(newest.clone());
        assert_eq!(storage.loaded.len(), MAX_CACHED_PROJECTS);
        assert!(storage.loaded.contains(&newest));
        assert!(storage.loaded.contains(&project(2)));
        assert!(storage.agent_models.contains_key(&project(2)));

        let next = project(MAX_CACHED_PROJECTS + 1);
        storage.mark_loaded(next.clone());
        assert_eq!(storage.loaded.len(), MAX_CACHED_PROJECTS);
        assert!(!storage.loaded.contains(&project(2)));
        assert!(!storage.agent_models.contains_key(&project(2)));
        assert!(storage.loaded.contains(&project(0)));
        assert!(storage.agent_models.contains_key(&project(0)));
        assert!(storage.loaded.contains(&next));
    }
}
