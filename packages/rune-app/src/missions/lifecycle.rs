mod panel;
mod programming;
mod readback;
mod runtime;
mod state;
#[cfg(test)]
mod tests;

use codenomad_client::{
    Receiver, Sender,
    backend::Backend,
    bounded,
    missions::{LifecycleAction, LifecycleOutcome, LifecycleRequest, LifecycleTarget, MapHeader},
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
            // Its conversation was created since, or is gone.
            && intent.coordinator.starts_with("pending:")
                != source.coordinator.starts_with("pending:"))
}
