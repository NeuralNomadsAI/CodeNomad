use super::{
    CAPACITY, Intent, Lifecycle, LifecycleUpdate, LifecycleUpdates, MissionKey, Source,
    programming::{self, Step},
    remember_feedback, same_or_materialized_target,
};
use crate::platform;
use codenomad_client::{
    Wake,
    backend::Backend,
    bounded,
    missions::{
        CalendarAction, CreatedMission, DeleteMissionOutcome, LifecycleAction, LifecycleOutcome,
        LifecycleRequest, LifecycleTarget,
    },
};

impl LifecycleUpdates {
    pub(in crate::missions) async fn start(
        &self,
        backend: &Backend,
        wake: &Wake,
        created: &CreatedMission,
    ) {
        let Some(source) = created
            .lifecycle_target
            .clone()
            .and_then(|target| Source::for_target(&self.occurrence, backend, target))
        else {
            return;
        };
        let Ok(request) = LifecycleRequest::new(LifecycleAction::Start, created.revision, false)
        else {
            return;
        };
        let mut intent = Intent::new(&source, request, None);
        intent.launch(backend.clone(), wake.clone());
        // The creation task owns the send. The window receives its flight even
        // when the submitting panel has been suspended or dropped.
        let update = LifecycleUpdate::AutomaticPlay(Box::new((source, intent)));
        if self.out.send(update).await.is_ok() {
            wake();
        }
    }

    pub(in crate::missions) async fn deleted(
        &self,
        backend: &Backend,
        wake: &Wake,
        id: &str,
        outcome: &DeleteMissionOutcome,
    ) {
        if matches!(
            outcome,
            DeleteMissionOutcome::Deleted
                | DeleteMissionOutcome::PendingCleanup
                | DeleteMissionOutcome::Missing
        ) && let Some(key) = MissionKey::for_backend(backend, id)
            && self.out.send(LifecycleUpdate::Deleted(key)).await.is_ok()
        {
            wake();
        }
    }
}

impl Intent {
    pub(super) fn new(
        source: &Source,
        request: LifecycleRequest,
        predecessor: Option<LifecycleRequest>,
    ) -> Self {
        Self {
            target: source.target.clone(),
            request,
            predecessor,
            automatic_play: false,
            flight: None,
            checking: None,
            checked: None,
            acknowledged: None,
            programming: None,
            step: Step::Mission,
        }
    }

    fn launch(&mut self, backend: Backend, wake: Wake) {
        let (out, inbox) = bounded(1);
        self.flight = Some(inbox);
        if self.step != Step::CheckStalePause {
            self.checked = None;
        }
        let target = self.target.clone();
        let request = self.request.clone();
        let programming = self.programming.clone();
        let step = self.step;
        platform::spawn(async move {
            let result = programming::run(&backend, &target, &request, programming, step).await;
            if out.send(result).await.is_ok() {
                wake();
            }
        });
    }
}

impl Lifecycle {
    pub fn start(
        &mut self,
        source: &Source,
        request: LifecycleRequest,
        predecessor: Option<LifecycleRequest>,
        backend: Backend,
        wake: Wake,
    ) {
        self.start_programmed(source, request, predecessor, backend, wake, None);
    }

    pub(super) fn start_programmed(
        &mut self,
        source: &Source,
        request: LifecycleRequest,
        predecessor: Option<LifecycleRequest>,
        backend: Backend,
        wake: Wake,
        programming: Option<CalendarAction>,
    ) {
        if self.busy(source)
            || !self.intents.contains_key(&source.mission) && self.intents.len() >= CAPACITY
        {
            return;
        }
        let intent = self
            .intents
            .entry(source.mission.clone())
            .or_insert_with(|| {
                let mut intent = Intent::new(source, request.clone(), predecessor);
                if let Some(action) = programming {
                    intent.step = Step::Discover(action);
                }
                intent
            });
        if !same_or_materialized_target(&intent.target, &source.target)
            || intent.request != request
            || intent.flight.is_some()
            || intent.checking.is_some()
            || intent.acknowledged.is_some()
        {
            return;
        }
        if intent.target != source.target {
            intent.target = source.target.clone();
        }
        self.feedback.retain(|(key, _, _)| key != &source.mission);
        intent.launch(backend, wake);
    }

    pub fn poll(&mut self) -> Vec<(MissionKey, LifecycleTarget, LifecycleOutcome)> {
        while let Ok(update) = self.updates_in.try_recv() {
            match update {
                LifecycleUpdate::AutomaticPlay(play) => {
                    let (source, mut intent) = *play;
                    intent.automatic_play = true;
                    self.intents.entry(source.mission).or_insert(intent);
                }
                LifecycleUpdate::Deleted(key) => {
                    self.intents.remove(&key);
                    self.feedback.retain(|(mission, _, _)| mission != &key);
                    if self
                        .current
                        .as_ref()
                        .is_some_and(|source| source.mission == key)
                    {
                        self.current = None;
                    }
                    if self
                        .confirmation
                        .as_ref()
                        .is_some_and(|(source, _)| source.mission == key)
                    {
                        self.confirmation = None;
                    }
                    self.deletion_settled = true;
                }
            }
        }
        let mut finished = Vec::new();
        self.intents.retain(|source, intent| {
            let Some((step, programming, outcome)) = intent
                .flight
                .as_ref()
                .and_then(|inbox| inbox.try_recv().ok())
            else {
                return true;
            };
            finished.push((source.clone(), intent.target.clone(), outcome));
            intent.flight = None;
            intent.step = step;
            intent.programming = programming;
            if let LifecycleOutcome::Acknowledged(revision) = outcome {
                if intent.automatic_play {
                    return false;
                }
                intent.acknowledged = Some(revision);
            }
            if outcome == LifecycleOutcome::Rejected {
                let key = match intent.request.action {
                    LifecycleAction::Start => "missions.control.run.rejected.start",
                    LifecycleAction::Pause => "missions.control.run.rejected.pause",
                    LifecycleAction::Stop => "missions.control.run.rejected.stop",
                };
                remember_feedback(&mut self.feedback, source, &intent.target, key);
            }
            outcome != LifecycleOutcome::Rejected
        });
        finished
    }

    pub(crate) fn take_deletion_settled(&mut self) -> bool {
        std::mem::take(&mut self.deletion_settled)
    }
}
