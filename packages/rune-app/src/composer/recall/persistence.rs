use super::{Entry, MAX_ENTRIES, Project, scope};
use crate::{Phase, State, backend::Backend, platform};
use codenomad_client::{Receiver, Sender, bounded, prompt_history};
use rune::edit::TextEdit;
use std::collections::{BTreeMap, HashMap, VecDeque};

type Model = (String, String);
type AgentModelMap = BTreeMap<String, Model>;
type ReadPayload = (Vec<String>, AgentModelMap, Vec<u64>);

const MAX_CACHED_PROJECTS: usize = 128;

enum Job {
    Read(Backend, Project),
    Append(Backend, Project, String),
    SetAgentModel(Backend, Project, String, String, String),
}

#[derive(Default)]
struct PendingChanges {
    unsent: prompt_history::Document,
    additions: prompt_history::Document,
    base: Vec<u64>,
    models: BTreeMap<String, ModelChange>,
}

#[derive(Default)]
struct ModelChange {
    before: Option<Model>,
    attempted: Option<Model>,
    desired: Model,
}

fn fingerprint(text: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hash = DefaultHasher::new();
    text.hash(&mut hash);
    hash.finish()
}

impl PendingChanges {
    fn rebase(&mut self, history: &[String], models: &AgentModelMap) -> Vec<u64> {
        let current: Vec<_> = history.iter().map(|text| fingerprint(text)).collect();
        let mut confirmed = Vec::new();
        let attempted = self.additions.history();
        if !attempted.is_empty() {
            // Only a new prefix can confirm a lost PUT. The bounded history may shed its tail.
            let added = (0..current.len())
                .find(|&start| self.base.starts_with(&current[start..]))
                .unwrap_or(current.len());
            if history[..added].ends_with(attempted) {
                confirmed.extend(attempted.iter().rev().map(|text| fingerprint(text)));
                self.additions = Default::default();
            }
        }
        self.base = current;
        self.models.retain(|agent, change| {
            let current = models.get(agent);
            change.attempted.is_none()
                || current == change.before.as_ref()
                || current == change.attempted.as_ref()
        });
        confirmed
    }
}

#[derive(Default)]
struct FailedWrites {
    pending: VecDeque<(Project, PendingChanges)>,
    written: VecDeque<(Project, Vec<u64>)>,
}

impl FailedWrites {
    fn take<T: Default>(queue: &mut VecDeque<(Project, T)>, key: &Project) -> T {
        queue
            .iter()
            .position(|(project, _)| project == key)
            .and_then(|index| queue.remove(index))
            .map_or_else(T::default, |(_, value)| value)
    }

    fn store(&mut self, key: Project, changes: PendingChanges) {
        // Failed reads and writes remain local until the next explicit submission.
        if self.pending.len() == 16 {
            self.pending.pop_front();
        }
        self.pending.push_back((key, changes));
    }

    fn read_payload(&mut self, key: &Project, document: prompt_history::Document) -> ReadPayload {
        let models = document.agent_models();
        let mut written = Self::take(&mut self.written, key);
        if let Some((_, pending)) = self.pending.iter_mut().find(|(project, _)| project == key) {
            written.extend(pending.rebase(document.history(), &models));
        }
        (document.history().to_vec(), models, written)
    }

    async fn update(
        &mut self,
        backend: &Backend,
        key: Project,
        edit: impl FnOnce(&mut PendingChanges),
    ) {
        let mut pending = Self::take(&mut self.pending, &key);
        let Ok(mut document) = prompt_history::read_document(backend).await else {
            edit(&mut pending);
            self.store(key, pending);
            return;
        };
        // Rebase just our edits: another window may have saved since the failed PUT.
        let models = document.agent_models();
        let mut confirmed = pending.rebase(document.history(), &models);
        edit(&mut pending);
        // A failed GET never sent these entries, even if the same text is already present.
        let unsent = std::mem::take(&mut pending.unsent);
        if pending.additions.history().is_empty() {
            pending.additions = unsent;
        } else {
            for text in unsent.history().iter().rev() {
                pending.additions.prepend(text.clone());
            }
        }
        let mut changed = !pending.additions.history().is_empty();
        for text in pending.additions.history().iter().rev() {
            document.prepend(text.clone());
        }
        for (agent, change) in &mut pending.models {
            change.before = models.get(agent).cloned();
            change.attempted = Some(change.desired.clone());
            let (provider, model) = &change.desired;
            changed |= document.set_agent_model(agent.clone(), provider.clone(), model.clone());
        }
        if changed {
            match document.write(backend).await {
                Ok(true) => {
                    let added = pending.additions.history();
                    confirmed.extend(added.iter().rev().map(|text| fingerprint(text)));
                }
                Ok(false) => {}
                Err(_) => self.store(key.clone(), pending),
            }
        }
        if !confirmed.is_empty() {
            let mut written = Self::take(&mut self.written, &key);
            written.extend(confirmed);
            written.drain(..written.len().saturating_sub(MAX_ENTRIES));
            if self.written.len() == MAX_CACHED_PROJECTS {
                self.written.pop_front();
            }
            self.written.push_back((key, written));
        }
    }

    async fn append(&mut self, backend: &Backend, key: Project, text: String) {
        self.update(backend, key, |pending| pending.unsent.prepend(text))
            .await;
    }

    async fn set_agent_model(
        &mut self,
        backend: &Backend,
        key: Project,
        agent: String,
        provider_id: String,
        model_id: String,
    ) {
        self.update(backend, key, |pending| {
            pending.models.entry(agent).or_default().desired = (provider_id, model_id);
        })
        .await;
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
                                .map(|doc| failed.read_payload(&project, doc));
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
    } else {
        // One attempt per focus, even if the request fails while the field stays focused.
        s.prompt_history.persistence.last_binding = None;
    }
    let history = &mut s.prompt_history;
    while let Some((project, payload)) = history
        .persistence
        .pipe
        .as_ref()
        .and_then(|(_, read)| read.try_recv().ok())
    {
        history.persistence.loading.retain(|p| p != &project);
        let Some((mut texts, agent_models, mut written)) = payload else {
            continue;
        };
        history.persistence.mark_loaded(project.clone());
        let slot = history.persistence.agent_models_slot(project.clone());
        for (agent, model) in agent_models {
            slot.entry(agent).or_insert(model);
        }
        // Consume one stored occurrence per confirmed write still present in local recall.
        for entry in history
            .entries
            .iter()
            .filter(|e| e.project == project && e.id > 0)
        {
            if written.is_empty() {
                break;
            }
            let Some(row) = texts.iter().position(|text| *text == entry.resolved) else {
                continue;
            };
            let hash = fingerprint(&texts[row]);
            if let Some(index) = written.iter().position(|&id| id == hash) {
                written.swap_remove(index);
                texts.remove(row);
            }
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
                kind: super::InputKind::StoredText,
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
    fn a_failed_put_keeps_local_changes_for_the_next_submission() {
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
                let refresh = http.accept().await;
                assert!(refresh.header.starts_with("GET "));
                refresh
                    .reply(
                        200,
                        json!({"messageHistory":["old"], "agentModelSelections":models}),
                    )
                    .await;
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
            assert_eq!(failed.pending.len(), 1);
            after_idle.recv().await.unwrap();
            failed.append(&backend, key, "second".into()).await;
            assert!(failed.pending.is_empty());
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
                Some((vec!["foreign".into()], BTreeMap::new(), vec![])),
            ))
            .unwrap();
        results
            .try_send((
                Project::Unbound,
                Some((
                    (0..100).map(|n| format!("stored {n}")).collect(),
                    BTreeMap::new(),
                    vec![],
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

    #[test]
    fn draft_review_refocusing_retries_a_failed_history_read() {
        let mut s = crate::init();
        s.phase = Phase::Ready;
        let mut backend = Backend::unauthenticated("http://127.0.0.1:9/").unwrap();
        backend.session_directory = Some("/repo".into());
        s.composer.picker.bind(backend);
        let (jobs, worker) = bounded(1);
        let (results, read) = bounded(1);
        s.prompt_history.persistence.pipe = Some((jobs, read));
        s.draft.focused = true;
        poll(&mut s);
        let Job::Read(_, project) = worker.try_recv().unwrap() else {
            panic!("expected initial read");
        };
        results.try_send((project, None)).unwrap();
        poll(&mut s);
        poll(&mut s);
        assert!(worker.is_empty());
        s.draft.focused = false;
        poll(&mut s);
        s.draft.focused = true;
        poll(&mut s);
        assert!(matches!(worker.try_recv(), Ok(Job::Read(..))));
    }

    #[test]
    fn draft_review_retry_keeps_history_written_by_another_window() {
        use crate::files::test_http::Http;
        use serde_json::json;

        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session_directory = Some("/repo".into());
            let key = Project::Direct(backend.base.clone(), "/repo".into());
            let exchange = tokio::spawn(async move {
                let mut document = json!({"messageHistory":["old"]});
                for status in [503, 503, 204, 204, 204] {
                    let mut request = http.accept().await;
                    if request.header.starts_with("GET ") {
                        request.reply(200, document.clone()).await;
                        request = http.accept().await;
                    }
                    assert!(request.header.starts_with("PUT "));
                    if status == 204 {
                        document = request.body.clone();
                    }
                    request.reply(status, json!({})).await;
                }
                document
            });
            let mut first = FailedWrites::default();
            let mut other = FailedWrites::default();
            first
                .set_agent_model(
                    &backend,
                    key.clone(),
                    "build".into(),
                    "fixture".into(),
                    "local".into(),
                )
                .await;
            first.append(&backend, key.clone(), "first".into()).await;
            other
                .set_agent_model(
                    &backend,
                    key.clone(),
                    "build".into(),
                    "fixture".into(),
                    "remote".into(),
                )
                .await;
            other.append(&backend, key.clone(), "other".into()).await;
            first.append(&backend, key, "second".into()).await;
            let document = exchange.await.unwrap();
            assert_eq!(
                document["messageHistory"],
                json!(["second", "first", "other", "old"])
            );
            assert_eq!(
                document["agentModelSelections"]["build"]["modelId"],
                "remote"
            );
        });
    }

    #[test]
    fn review_input_failed_model_read_keeps_the_latest_choice() {
        use crate::files::test_http::Http;
        use serde_json::json;

        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session_directory = Some("/repo".into());
            let key = Project::Direct(backend.base.clone(), "/repo".into());
            let exchange = tokio::spawn(async move {
                let original = json!({"agentModelSelections":{
                    "build":{"providerId":"fixture","modelId":"M0"}
                }});
                http.accept().await.reply(200, original.clone()).await;
                let first = http.accept().await;
                assert_eq!(first.body["agentModelSelections"]["build"]["modelId"], "M1");
                first.reply(503, json!({})).await;
                let failed = http.accept().await;
                assert!(failed.header.starts_with("GET "));
                failed.reply(503, json!({})).await;
                let refresh = http.accept().await;
                assert!(refresh.header.starts_with("GET "));
                refresh.reply(200, original).await;
                let last = http.accept().await;
                let body = last.body.clone();
                last.reply(204, json!({})).await;
                body
            });
            let mut writes = FailedWrites::default();
            for model in ["M1", "M2"] {
                writes
                    .set_agent_model(
                        &backend,
                        key.clone(),
                        "build".into(),
                        "fixture".into(),
                        model.into(),
                    )
                    .await;
            }
            writes.append(&backend, key, "next".into()).await;
            let body = exchange.await.unwrap();
            assert_eq!(body["messageHistory"], json!(["next"]));
            assert_eq!(body["agentModelSelections"]["build"]["modelId"], "M2");
        });
    }

    #[test]
    fn review_input_retry_preserves_a_repeated_prompt_after_refusal() {
        use crate::files::test_http::Http;
        use serde_json::json;

        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session_directory = Some("/repo".into());
            let key = Project::Direct(backend.base.clone(), "/repo".into());
            let exchange = tokio::spawn(async move {
                let original = json!({"messageHistory":["B","A"]});
                http.accept().await.reply(200, original.clone()).await;
                let first = http.accept().await;
                assert_eq!(first.body["messageHistory"], json!(["A", "B", "A"]));
                first.reply(503, json!({})).await;
                http.accept().await.reply(200, original).await;
                let last = http.accept().await;
                let history = last.body["messageHistory"].clone();
                last.reply(204, json!({})).await;
                history
            });
            let mut writes = FailedWrites::default();
            writes.append(&backend, key.clone(), "A".into()).await;
            writes.append(&backend, key, "C".into()).await;
            assert_eq!(exchange.await.unwrap(), json!(["C", "A", "B", "A"]));
        });
    }

    #[test]
    fn review_input_lost_put_and_failed_get_keep_only_the_unsent_repeat() {
        use crate::files::test_http::Http;
        use serde_json::json;

        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session_directory = Some("/repo".into());
            let key = Project::Direct(backend.base.clone(), "/repo".into());
            let exchange = tokio::spawn(async move {
                http.accept()
                    .await
                    .reply(200, json!({"messageHistory":["B","A"]}))
                    .await;
                let first = http.accept().await;
                assert_eq!(first.body["messageHistory"], json!(["A", "B", "A"]));
                drop(first); // Saved, but the reply never reached the client.
                let failed = http.accept().await;
                assert!(failed.header.starts_with("GET "));
                failed.reply(503, json!({})).await;
                let refresh = http.accept().await;
                assert!(refresh.header.starts_with("GET "));
                refresh
                    .reply(200, json!({"messageHistory":["other","A","B","A"]}))
                    .await;
                let last = http.accept().await;
                let history = last.body["messageHistory"].clone();
                last.reply(204, json!({})).await;
                history
            });
            let mut writes = FailedWrites::default();
            for text in ["A", "A", "C"] {
                writes.append(&backend, key.clone(), text.into()).await;
            }
            assert_eq!(
                exchange.await.unwrap(),
                json!(["C", "A", "other", "A", "B", "A"])
            );
        });
    }

    fn recall_after_failed_read(previous: &[&str], accepted: bool) -> Vec<String> {
        use crate::files::test_http::{Http, wait};
        use serde_json::json;

        platform::block_on(async {
            let http = Http::new().await;
            let mut backend = http.backend.clone();
            backend.session_directory = Some("/repo".into());
            let mut s = crate::init();
            s.phase = Phase::Ready;
            s.composer.picker.bind(backend);
            let (wake, ready) = bounded(1);
            s.wake = std::sync::Arc::new(move || {
                let _ = wake.try_send(());
            });
            s.draft.focused = true;
            poll(&mut s);
            http.accept().await.reply(503, json!({})).await;
            wait(ready.recv()).await.unwrap();
            poll(&mut s);

            s.draft.replace_text("A");
            assert!(super::super::record_prompt_attempt(
                &mut s,
                "msg_a",
                "A".into()
            ));
            settle_recall(&mut s, "msg_a");
            s.draft.clear();
            s.draft.focused = false;
            poll(&mut s);
            http.accept()
                .await
                .reply(200, json!({"messageHistory":previous}))
                .await;
            let put = http.accept().await;
            assert!(put.header.starts_with("PUT "));
            let saved = put.body.clone();
            let mut expected = vec!["A"];
            expected.extend_from_slice(previous);
            assert_eq!(saved["messageHistory"], json!(expected));
            put.reply(if accepted { 204 } else { 503 }, json!({})).await;

            s.draft.focused = true;
            poll(&mut s);
            let refresh = http.accept().await;
            assert!(refresh.header.starts_with("GET "));
            let current = if accepted {
                saved
            } else {
                json!({"messageHistory":previous})
            };
            refresh.reply(200, current).await;
            while !s.prompt_history.persistence.loading.is_empty() {
                wait(ready.recv()).await.unwrap();
                poll(&mut s);
            }
            let mut recalled = Vec::new();
            let mut tx = rune::Tx::default();
            while super::super::can_browse(&s, true) {
                assert!(super::super::step(&mut s, true, true, &mut tx));
                recalled.push(s.draft.text.clone());
                assert!(recalled.len() <= MAX_ENTRIES);
            }
            recalled
        })
    }

    #[test]
    fn final_input_refocus_recalls_a_persisted_local_prompt_once() {
        assert_eq!(recall_after_failed_read(&["B"], true), ["A", "B"]);
    }

    #[test]
    fn final_input_refocus_keeps_a_real_repeat_of_the_local_prompt() {
        for accepted in [true, false] {
            assert_eq!(
                recall_after_failed_read(&["A", "B"], accepted),
                ["A", "A", "B"]
            );
        }
    }
}
