mod programming;

use super::Panel;
use crate::platform;
use codenomad_client::{
    Receiver, Sender, Wake,
    backend::Backend,
    bounded,
    missions::{
        CalendarAction, ControlReceipt, CreatedMission, DeleteMissionOutcome, LifecycleAction,
        LifecycleOutcome, LifecycleRequest, LifecycleTarget, MapHeader, RunState, Status,
    },
};
use programming::{Programming, Step};
use std::collections::{HashMap, VecDeque};

const CAPACITY: usize = 64;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Source {
    occurrence: String,
    workspace: String,
    mission: MissionKey,
    target: LifecycleTarget,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub(crate) struct MissionKey {
    server: String,
    id: String,
}

impl MissionKey {
    fn for_backend(backend: &Backend, mission: &str) -> Option<Self> {
        Some(Self {
            server: backend.client.server_identity()?.into(),
            id: mission.into(),
        })
    }
}

impl Source {
    pub(super) fn mission_key(&self) -> &MissionKey {
        &self.mission
    }

    pub fn new(occurrence: &str, backend: &Backend, header: &MapHeader) -> Option<Self> {
        Self::for_target(occurrence, backend, header.lifecycle_target())
    }

    fn for_target(occurrence: &str, backend: &Backend, target: LifecycleTarget) -> Option<Self> {
        Some(Self {
            occurrence: occurrence.into(),
            workspace: backend.workspace.clone(),
            mission: MissionKey::for_backend(backend, &target.mission)?,
            target,
        })
    }
}

pub(crate) enum Gesture {
    New(LifecycleAction, bool, u64),
    Check,
    Replay,
    StopDialog(u64),
    ConfirmStop(bool),
    ReadField(codenomad_client::missions::ControlPart, u64),
    ReceiptDetails(String, u64, Option<usize>),
}

impl Panel {
    pub(crate) fn with_lifecycle(mut self, owner: &Lifecycle, occurrence: &str) -> Self {
        self.one_time.lifecycle = Some(LifecycleUpdates {
            occurrence: occurrence.into(),
            out: owner.updates_out.clone(),
        });
        self
    }

    pub(crate) fn control_source(&self, occurrence: &str) -> Option<(Source, &MapHeader)> {
        let header = &self.detail.snapshot.as_ref()?.header;
        let source = Source::new(occurrence, &self.backend, header)?;
        Some((source, header))
    }

    pub(crate) fn control(
        &mut self,
        occurrence: &str,
        owner: &mut Lifecycle,
        source: &Source,
        gesture: Gesture,
    ) {
        let Some((target, header)) = self.control_source(occurrence) else {
            return;
        };
        if &target != source {
            return;
        }
        owner.retain_checks_for(Some(source));
        let revision = header.root.revision;
        let ready = self.detail.header_authoritative();
        let working = self.paused_mission_working();
        let allowed = |action, graceful| {
            ready
                && (if action == LifecycleAction::Stop {
                    owner.can_stop(source, header)
                } else {
                    owner.idle(source, header)
                })
                && Lifecycle::allow(header, action, graceful, working)
        };
        let mut predecessor = None;
        let mut programming = None;
        let request = match gesture {
            Gesture::ReadField(part, offset) => {
                self.read_control_field(part, offset);
                return;
            }
            Gesture::ReceiptDetails(id, witnessed, page) => {
                if ready && witnessed == revision {
                    self.control_fields.show_receipt(id, page);
                }
                return;
            }
            Gesture::New(action, graceful, witnessed)
                if witnessed == revision
                    && action != LifecycleAction::Stop
                    && allowed(action, graceful) =>
            {
                programming = match (action, graceful, header.root.run_state) {
                    (LifecycleAction::Pause, true, _) => Some(CalendarAction::Pause),
                    (LifecycleAction::Start, _, Some(RunState::Paused)) => {
                        Some(CalendarAction::Resume)
                    }
                    _ => None,
                };
                if programming.is_some() && self.calendars.busy_mutation() {
                    return;
                }
                LifecycleRequest::new(action, revision, graceful).ok()
            }
            Gesture::StopDialog(witnessed)
                if witnessed == revision && allowed(LifecycleAction::Stop, false) =>
            {
                owner.confirmation = Some((target, revision));
                None
            }
            Gesture::ConfirmStop(accepted) => {
                let confirmation = owner.confirmation.take();
                if !accepted || confirmation.as_ref().is_none_or(|(key, _)| key != source) {
                    return;
                }
                if confirmation
                    .as_ref()
                    .is_some_and(|(_, expected)| *expected == revision)
                    && ready
                    && owner.can_stop(source, header)
                    && Lifecycle::allow(header, LifecycleAction::Stop, false, working)
                {
                    let request =
                        LifecycleRequest::new(LifecycleAction::Stop, revision, false).ok();
                    if request.is_some() {
                        predecessor = durable(header);
                        owner.release_durable_intent(source, header);
                    }
                    request
                } else {
                    owner.set_feedback(&target, "missions.control.run.notSent.stop");
                    None
                }
            }
            Gesture::Check if owner.unresolved(source, header) && !owner.busy(source) => {
                if owner.check(source, header, false, self.detail.map_reads) {
                    self.refresh();
                }
                None
            }
            Gesture::Replay if ready && owner.replayable(source, revision) => {
                if owner.check(source, header, true, self.detail.map_reads) {
                    self.refresh();
                }
                None
            }
            _ => None,
        };
        if let Some(request) = request {
            owner.start_programmed(
                source,
                request,
                predecessor,
                self.backend.clone(),
                self.wake.clone(),
                programming,
            );
        }
    }

    pub(crate) fn settle_controls(
        &mut self,
        occurrence: &str,
        owner: &mut Lifecycle,
        finished: &[(MissionKey, LifecycleTarget, LifecycleOutcome)],
    ) {
        let Some((source, header)) = self.control_source(occurrence) else {
            return;
        };
        let ready = self.detail.header_authoritative();
        if let Some((_, _, outcome)) = finished.iter().find(|(key, target, _)| {
            *key == source.mission && same_or_materialized_target(target, &source.target)
        }) {
            if let LifecycleOutcome::Acknowledged(revision) = outcome {
                self.detail.observe(&source.target.mission, *revision);
            }
            self.refresh();
            (self.wake)();
        } else if (ready || !self.detail.busy())
            && let Some(request) =
                owner.readback(&source, ready.then_some(header), self.detail.map_reads)
        {
            owner.start(
                &source,
                request,
                None,
                self.backend.clone(),
                self.wake.clone(),
            );
        }
    }
}

pub(crate) struct Lifecycle {
    intents: HashMap<MissionKey, Intent>,
    current: Option<Source>,
    pub confirmation: Option<(Source, u64)>,
    feedback: VecDeque<(MissionKey, LifecycleTarget, &'static str)>,
    updates_out: Sender<LifecycleUpdate>,
    updates_in: Receiver<LifecycleUpdate>,
    deletion_settled: bool,
}

impl Default for Lifecycle {
    fn default() -> Self {
        let (updates_out, updates_in) = bounded(CAPACITY);
        Self {
            intents: HashMap::new(),
            current: None,
            confirmation: None,
            feedback: VecDeque::new(),
            updates_out,
            updates_in,
            deletion_settled: false,
        }
    }
}

enum LifecycleUpdate {
    AutomaticPlay(Box<(Source, Intent)>),
    Deleted(MissionKey),
}

#[derive(Clone)]
pub(super) struct LifecycleUpdates {
    occurrence: String,
    out: Sender<LifecycleUpdate>,
}

impl LifecycleUpdates {
    pub(super) async fn start(&self, backend: &Backend, wake: &Wake, created: &CreatedMission) {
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
        if self
            .out
            .send(LifecycleUpdate::AutomaticPlay(Box::new((source, intent))))
            .await
            .is_ok()
        {
            wake();
        }
    }

    pub(super) async fn deleted(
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

struct Intent {
    target: LifecycleTarget,
    request: LifecycleRequest,
    predecessor: Option<LifecycleRequest>,
    automatic_play: bool,
    flight: Option<Receiver<(Step, Option<Programming>, LifecycleOutcome)>>,
    checking: Option<(bool, u64)>,
    checked: Option<u64>,
    acknowledged: Option<u64>,
    programming: Option<Programming>,
    step: Step,
}

impl Intent {
    fn new(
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
    pub fn idle(&self, source: &Source, header: &MapHeader) -> bool {
        !self.unresolved(source, header) && !self.busy(source) && self.intents.len() < CAPACITY
    }

    pub fn can_stop(&self, source: &Source, header: &MapHeader) -> bool {
        !self.busy(source)
            && (self.intents.len() < CAPACITY || self.intents.contains_key(&source.mission))
            && self.intents.get(&source.mission).is_none_or(|intent| {
                same_or_materialized_target(&intent.target, &source.target)
                    && durable(header).as_ref() == Some(&intent.request)
                    && intent.acknowledged.is_none()
            })
    }

    fn release_durable_intent(&mut self, source: &Source, header: &MapHeader) {
        if self.intents.get(&source.mission).is_some_and(|intent| {
            same_or_materialized_target(&intent.target, &source.target)
                && durable(header).as_ref() == Some(&intent.request)
        }) {
            self.intents.remove(&source.mission);
        }
    }

    pub fn unresolved(&self, source: &Source, header: &MapHeader) -> bool {
        self.intents.contains_key(&source.mission) || durable(header).is_some()
    }

    pub fn busy(&self, source: &Source) -> bool {
        self.intents
            .get(&source.mission)
            .is_some_and(|intent| intent.flight.is_some() || intent.checking.is_some())
    }

    pub fn replayable(&self, source: &Source, revision: u64) -> bool {
        is_current_source(self.current.as_ref(), source)
            && self.intents.get(&source.mission).is_some_and(|intent| {
                same_or_materialized_target(&intent.target, &source.target)
                    && intent.checked == Some(revision)
                    && intent.flight.is_none()
                    && intent.acknowledged.is_none()
            })
    }

    pub fn allow(
        header: &MapHeader,
        action: LifecycleAction,
        graceful: bool,
        working: bool,
    ) -> bool {
        if header.root.status != Status::Active || header.root.run_state == Some(RunState::Stopped)
        {
            return false;
        }
        if header.root.stop_pending {
            return action == LifecycleAction::Stop;
        }
        match action {
            LifecycleAction::Start => matches!(
                header.root.run_state,
                Some(RunState::Prepared | RunState::Paused)
            ),
            LifecycleAction::Pause if graceful => {
                matches!(header.root.run_state, None | Some(RunState::Running))
            }
            LifecycleAction::Pause => {
                header.root.run_state == Some(RunState::Paused)
                    && header.root.graceful_pause.unwrap_or_else(|| {
                        header.control.as_ref().is_some_and(|control| {
                            control.action == LifecycleAction::Pause
                                && control.graceful == Some(true)
                        })
                    })
                    && working
            }
            LifecycleAction::Stop => true,
        }
    }

    pub fn check(&mut self, source: &Source, header: &MapHeader, resend: bool, since: u64) -> bool {
        if !is_current_source(self.current.as_ref(), source) || self.busy(source) {
            return false;
        }
        if !self.intents.contains_key(&source.mission)
            && self.intents.len() < CAPACITY
            && let Some(request) = durable(header)
        {
            self.intents
                .insert(source.mission.clone(), Intent::new(source, request, None));
        }
        if let Some(intent) = self.intents.get_mut(&source.mission)
            && same_or_materialized_target(&intent.target, &source.target)
            && intent.flight.is_none()
        {
            intent.checked = None;
            intent.checking = Some((resend, since));
            return true;
        }
        false
    }

    pub fn readback(
        &mut self,
        source: &Source,
        header: Option<&MapHeader>,
        observed: u64,
    ) -> Option<LifecycleRequest> {
        let intent = self.intents.get_mut(&source.mission)?;
        if intent.flight.is_some() || !same_or_materialized_target(&intent.target, &source.target) {
            return None;
        }
        if header.is_some() && intent.checking.is_some_and(|(_, since)| observed <= since) {
            return None;
        }
        let checking = intent.checking.take();
        let header = header?;
        if header.root.stop_pending
            && intent.acknowledged.is_none()
            && header.root.revision >= intent.request.expected_revision
        {
            // A failed interruption can leave the revision unchanged on a second attempt.
            // Only a new, confirmed Stop may repair the remaining sessions.
            self.intents.remove(&source.mission);
            self.set_feedback(source, "missions.control.run.rejected.stop");
            return None;
        }
        if intent
            .acknowledged
            .is_some_and(|revision| header.root.revision >= revision)
        {
            self.intents.remove(&source.mission);
            return None;
        }
        let receipt = header
            .control
            .as_ref()
            .filter(|receipt| completed(receipt, &intent.request));
        let superseded = match &header.control {
            Some(receipt) => {
                !receipt.matches(&intent.request)
                    && receipt.expected_revision >= intent.request.expected_revision
                    && header.root.revision > intent.request.expected_revision
            }
            None => {
                matches!(intent.step, Step::ResumeCalendar { revision, .. } if header.root.revision > revision)
            }
        };
        if intent.step == Step::PauseCalendar
            && header.root.revision > intent.request.expected_revision
            && !superseded
            && let Some((resend, _)) = checking
            && is_current_source(self.current.as_ref(), source)
        {
            // The original lifecycle CAS is stale and was never sent. A positive
            // calendar read can settle the held pause without another mutation.
            if !resend {
                intent.checked = Some(header.root.revision);
            }
            intent.step = if resend {
                Step::FinishStalePause
            } else {
                Step::CheckStalePause
            };
            return Some(intent.request.clone());
        }
        let calendar_current = match intent.step {
            Step::PauseCalendar => Some(header.root.revision == intent.request.expected_revision),
            Step::ResumeCalendar { revision, absent } => {
                // Idle between passes and a terminal Mission show the same last outcome.
                // Only an empty inventory and the exact Start receipt prove the calendar ended.
                if absent
                    && header.root.revision == revision
                    && receipt.and_then(|r| r.completed_revision) == Some(revision)
                    && matches!(header.root.status, Status::Completed | Status::Failed)
                {
                    self.intents.remove(&source.mission);
                    return None;
                }
                // Between passes even a paused calendar projects as running.
                // Without a receipt only the acknowledged Start revision is safe.
                Some(if header.control.is_none() {
                    header.root.revision == revision
                        && header.root.run_state == Some(RunState::Running)
                } else {
                    header.root.revision >= revision && receipt.is_some()
                })
            }
            _ => None,
        };
        if let Some(current) = calendar_current {
            if !current {
                if superseded {
                    self.intents.remove(&source.mission);
                    self.set_feedback(source, "missions.control.run.superseded");
                }
                return None;
            }
            if let Some((resend, _)) = checking
                && is_current_source(self.current.as_ref(), source)
            {
                intent.checked = Some(header.root.revision);
                return resend.then(|| intent.request.clone());
            }
            return None;
        }
        if let Some(revision) = receipt.and_then(|receipt| receipt.completed_revision)
            && intent
                .programming
                .as_ref()
                .is_some_and(|programming| programming.action == CalendarAction::Resume)
        {
            if intent.acknowledged.is_some() || !is_current_source(self.current.as_ref(), source) {
                return None;
            }
            intent.step = Step::ResumeCalendar {
                revision,
                absent: false,
            };
            return Some(intent.request.clone());
        }
        if receipt.is_some() {
            self.intents.remove(&source.mission);
        } else if superseded {
            self.intents.remove(&source.mission);
            self.set_feedback(source, "missions.control.run.superseded");
        } else if intent.request.action == LifecycleAction::Stop
            && header.root.revision > intent.request.expected_revision
            && header
                .control
                .as_ref()
                .is_none_or(|receipt| !receipt.matches(&intent.request))
        {
            self.intents.remove(&source.mission);
            self.set_feedback(source, "missions.control.run.rejected.stop");
        } else if let Some((resend, _)) = checking
            && is_current_source(self.current.as_ref(), source)
        {
            intent.checked = header
                .control
                .as_ref()
                .is_none_or(|receipt| {
                    if receipt.matches(&intent.request) {
                        receipt.pending > 0
                    } else {
                        receipt.pending == 0
                            || intent
                                .predecessor
                                .as_ref()
                                .is_some_and(|older| receipt.matches(older))
                    }
                })
                .then_some(header.root.revision);
            if resend && intent.checked.is_some() && intent.acknowledged.is_none() {
                return Some(intent.request.clone());
            }
        }
        None
    }

    pub fn retain_checks_for(&mut self, source: Option<&Source>) {
        if self.current.as_ref() != source {
            if source.is_none_or(|next| !is_current_source(self.current.as_ref(), next))
                && let Some(intent) = self
                    .current
                    .as_ref()
                    .and_then(|old| self.intents.get_mut(&old.mission))
            {
                intent.checking = None;
                intent.checked = None;
            }
            self.current = source.cloned();
        }
    }

    pub fn feedback(&self, source: &Source) -> Option<&'static str> {
        self.feedback.iter().find_map(|(key, target, label)| {
            (key == &source.mission && same_or_materialized_target(target, &source.target))
                .then_some(*label)
        })
    }

    fn set_feedback(&mut self, source: &Source, label: &'static str) {
        remember_feedback(&mut self.feedback, &source.mission, &source.target, label);
    }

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

    fn start_programmed(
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

fn remember_feedback(
    feedback: &mut VecDeque<(MissionKey, LifecycleTarget, &'static str)>,
    mission: &MissionKey,
    target: &LifecycleTarget,
    label: &'static str,
) {
    feedback.retain(|(key, _, _)| key != mission);
    if feedback.len() == CAPACITY {
        feedback.pop_front();
    }
    feedback.push_back((mission.clone(), target.clone(), label));
}

fn durable(header: &MapHeader) -> Option<LifecycleRequest> {
    let receipt = header
        .control
        .as_ref()
        .filter(|receipt| receipt.pending > 0)?;
    Some(LifecycleRequest {
        action: receipt.action,
        request_id: receipt.request_id.clone(),
        expected_revision: receipt.expected_revision,
        graceful: receipt.graceful,
    })
}

fn is_current_source(current: Option<&Source>, source: &Source) -> bool {
    current.is_some_and(|current| same_or_materialized_source(current, source))
}

fn same_or_materialized_source(current: &Source, source: &Source) -> bool {
    current.occurrence == source.occurrence
        && current.workspace == source.workspace
        && current.mission == source.mission
        && same_or_materialized_target(&current.target, &source.target)
}

fn same_or_materialized_target(intent: &LifecycleTarget, source: &LifecycleTarget) -> bool {
    intent == source
        || (intent.mission == source.mission
            && intent.project == source.project
            && intent.canonical == source.canonical
            && intent.coordinator_location == source.coordinator_location
            && intent.coordinator.starts_with("pending:")
            && !source.coordinator.starts_with("pending:"))
}

fn completed(receipt: &ControlReceipt, request: &LifecycleRequest) -> bool {
    receipt.matches(request)
        && receipt.pending == 0
        && receipt.unconfirmed_receipts == 0
        && receipt.completed_revision.is_some()
}

#[cfg(test)]
mod tests;
