use super::Panel;
use codenomad_client::missions::{RequestIdentity, Task, TaskStatus, Template};
use rune::Tx;
use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

pub(super) type OpenQuestion<S> = Rc<dyn Fn(&mut S, RequestIdentity, &mut Tx)>;

#[derive(Default)]
pub(super) struct Questions {
    pub by_task: HashMap<String, RequestIdentity>,
    pub mission: Option<RequestIdentity>,
}

impl Panel {
    pub(super) fn questions(&self) -> Questions {
        let Some(snapshot) =
            self.detail.snapshot.as_ref().filter(|snapshot| {
                self.selected.as_deref() == Some(snapshot.header.root.id.as_str())
            })
        else {
            return Questions::default();
        };
        let root = &snapshot.header.root;
        let coordinator = root.coordinator_session_id();
        let questions: Vec<_> = self.qualified_questions(&root.id, root.revision).collect();
        if questions.is_empty() {
            return Questions::default();
        }
        let mut actors = HashMap::new();
        let mut children = HashMap::new();
        let mut decisions = HashMap::new();
        for question in &questions {
            if question.actor_session_id != coordinator {
                actors
                    .entry(question.actor_session_id.as_str())
                    .or_insert(*question);
            } else if let Some(child) = question.coordinator_child.as_deref() {
                children.entry(child).or_insert(*question);
            } else if question.request.session_id == coordinator {
                for task in &question.decision_tasks {
                    decisions.entry(task.as_str()).or_insert(*question);
                }
            }
        }
        let mut result = Questions::default();
        let native_links = self.question_task_links(&root.id, root.revision);
        for task in snapshot.tasks.iter().filter(|task| is_live(task)) {
            let actor = task
                .actor_session_id()
                .filter(|actor| *actor != coordinator);
            let decision = (root.template() == Template::Wayfinder && task.role() == "decision")
                .then(|| decisions.get(task.key.as_str()))
                .flatten();
            let question = decision
                .or_else(|| actor.and_then(|id| actors.get(id).or_else(|| children.get(id))))
                .or_else(|| {
                    native_links.and_then(|links| children.get(links.get(&task.key)?.as_str()))
                });
            if let Some(question) = question {
                result
                    .by_task
                    .insert(task.id.clone(), question.request.clone());
            }
        }
        let carried: HashSet<_> = result.by_task.values().collect();
        result.mission = questions
            .into_iter()
            .find(|question| {
                !self.is_mission_expanded(&root.id) || !carried.contains(&question.request)
            })
            .map(|question| question.request.clone());
        result
    }

    pub(super) fn selected_question(&self) -> Option<RequestIdentity> {
        let mut questions = self.questions();
        if let Some(task) = &self.selected_task {
            questions.by_task.remove(&task.task_id)
        } else {
            questions.mission.or_else(|| {
                (!self.observation.questions_complete())
                    .then(|| self.closed_row_question(self.selected.as_deref()?))
                    .flatten()
            })
        }
    }

    pub(crate) fn matches_active_question(&self, request: &RequestIdentity) -> bool {
        let Some(mission) = self.selected.as_deref() else {
            return false;
        };
        if let Some(snapshot) = self
            .detail
            .snapshot
            .as_ref()
            .filter(|snapshot| snapshot.header.root.id == mission)
            && self
                .qualified_questions(mission, snapshot.header.root.revision)
                .any(|q| &q.request == request)
        {
            return true;
        }
        !self.observation.questions_complete()
            && self.closed_row_questions(mission).any(|q| q == request)
    }

    fn qualified_questions(
        &self,
        mission: &str,
        revision: u64,
    ) -> impl Iterator<Item = &codenomad_client::missions::MissionQuestion> {
        let complete = self.observation.questions_complete();
        self.observation.questions().chain(
            self.cached_task_questions(mission, revision)
                .filter(move |q| !complete && self.observation.request_pending(&q.request)),
        )
    }
}

fn is_live(task: &Task) -> bool {
    !matches!(
        task.status,
        TaskStatus::Completed | TaskStatus::Failed | TaskStatus::Withdrawn
    ) && task.replaced_by_task_key().is_none()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{files::test_http::Http, platform::reads::Reads};
    use codenomad_client::missions::{
        Activity, Actor, ActorState, Coverage, MissionQuestion, Window,
    };
    use rune::{Env, Runtime, edit::TextEdit};
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn task_activation_opens_its_exact_question_and_settlement_removes_the_action() {
        crate::platform::block_on(async {
            let http = Http::new().await;
            let mut panel = Panel::new(
                http.backend,
                Some("project".into()),
                Reads::default(),
                Arc::new(|| {}),
            );
            let task = |key: &str, role: &str, actor: Option<&str>| {
                serde_json::from_value::<Task>(json!({
                "id":key,"key":key,"title":key,"role":role,"status":"ready","actorSessionId":actor,
                "blockedBy":[],"order":0,"createdAt":1,"updatedAt":1,"dependents":0,
                "reportCount":0,"outstandingExecution":false
            })).unwrap()
            };
            panel.selected = Some("mission".into());
            panel.detail.snapshot = Some(super::super::detail::Snapshot {
                header: serde_json::from_value(json!({
                    "root":{"version":1,"id":"mission","projectID":"project","projectCanonical":"/fixture",
                        "excerpt":"Fixture","template":"wayfinder","status":"active","coordinatorSessionId":"coord",
                        "revision":1,"createdAt":1,"updatedAt":1,"historyTruncated":false,"bodies":{}},
                    "collections":{},"tasks":{"page":{"order":"","offset":0,"end":2,"total":2,"counts":{},"reports":0},
                        "pins":[],"reportPins":[],"version":""}
                })).unwrap(),
                tasks: Rc::new(super::super::task_rows::TaskRows::new(vec![
                    task("choose", "decision", None),
                    task("worker", "research", Some("worker-session")),
                ])),
                reports: Default::default(), end: 2, attention_end: 0,
            });
            let coordinator = RequestIdentity {
                session_id: "coord".into(),
                id: "form-exact".into(),
                form: true,
            };
            let helper = RequestIdentity {
                session_id: "helper".into(),
                id: "permission-exact".into(),
                form: false,
            };
            panel.observation.fixture_page(Activity {
                revision: 1,
                observed_at: 1.0,
                window: Window {
                    order: "order".into(),
                    offset: 0,
                    end: 2,
                    total: 2,
                },
                coverage: Coverage::Observed,
                requests: Coverage::Observed,
                questions: vec![
                    MissionQuestion {
                        request: coordinator.clone(),
                        actor_session_id: "coord".into(),
                        coordinator_child: None,
                        decision_tasks: vec!["choose".into()],
                    },
                    MissionQuestion {
                        request: helper.clone(),
                        actor_session_id: "worker-session".into(),
                        coordinator_child: None,
                        decision_tasks: vec![],
                    },
                ],
                actors: vec![Actor {
                    session_id: "worker-session".into(),
                    title: "Worker".into(),
                    state: ActorState::Permission,
                    request: Some(ActorState::Permission),
                }],
                family_sessions: None,
                native_children: vec![],
            });
            let mut rt = Runtime::new(
                (panel, TextEdit::new(""), Vec::<RequestIdentity>::new()),
                |s, _| {
                    crate::strings::with_locale("en", || {
                        super::super::panel_body(
                            &s.0,
                            |s: &mut (Panel, TextEdit, Vec<RequestIdentity>)| {
                                (Some(&mut s.0), &mut s.1)
                            },
                            None,
                            Some(Rc::new(
                                |state: &mut (Panel, TextEdit, Vec<RequestIdentity>),
                                 request,
                                 _: &mut Tx| {
                                    assert!(state.0.matches_active_question(&request));
                                    state.2.push(request);
                                },
                            )),
                            false,
                            |_, _| {},
                        )
                    })
                },
                (420.0, 620.0),
                Env::new(false, 1.0),
            );
            rt.frame(0.0);
            assert!(
                rt.accessibility_json()
                    .to_string()
                    .contains("Opens its question")
            );
            for key in ["choose", "worker"] {
                let (x, y) = rt.find(&format!("mission-task-select-{key}")).unwrap();
                rt.pointer_down(x, y);
                rt.pointer_up(x, y);
                rt.frame(0.02);
            }
            assert_eq!(rt.state.2, [coordinator.clone(), helper.clone()]);
            rt.state.0.fixture_set_visible(true);
            rt.state.0.follow_conversation = true;
            for key in ["choose", "worker"] {
                rt.click(&format!("mission-task-select-{key}"));
                rt.frame(0.02);
            }
            assert_eq!(rt.state.2.len(), 2);
            assert!(
                rt.state
                    .0
                    .take_pending_conversation(Some("other"))
                    .is_none()
            );
            assert_eq!(
                rt.state.0.take_pending_conversation(Some("helper")),
                Some((helper.session_id.clone(), Some(helper.clone())))
            );
            rt.click("mission-toolbar-open-conversation");
            rt.frame(0.02);
            rt.click("mission-toolbar-open-conversation");
            rt.frame(0.02);
            assert_eq!(
                rt.state.0.take_pending_conversation(None),
                Some(("worker-session".into(), None))
            );
            rt.state.0.follow_conversation = false;
            rt.update(|s, tx| {
                s.0.settle_question(&coordinator);
                s.0.settle_question(&helper);
                tx.instant();
            });
            rt.frame(0.02);
            assert!(
                !rt.accessibility_json()
                    .to_string()
                    .contains("Opens its question")
            );
            let (x, y) = rt.find("mission-task-select-worker").unwrap();
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(0.02);
            assert_eq!(rt.state.2, [coordinator, helper]);
        });
    }
}
