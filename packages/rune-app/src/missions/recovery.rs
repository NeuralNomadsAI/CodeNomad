use super::{Lifecycle, Panel, Source, directory::StagedAction, lifecycle::MissionKey};
use crate::{State, strings::t};
use codenomad_client::{
    Receiver, bounded,
    missions::{
        ActorState, LifecycleTarget, MapHeader, RecoveryOutcome, RecoveryTarget, RunState, Status,
    },
};
use rune::{El, Tx};
use rune_theme_codenomad::missions::{self as theme, CalloutTone};
use std::{collections::HashMap, rc::Rc};

#[cfg(test)]
mod tests;

const CAPACITY: usize = 64;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key(MissionKey, String, RecoveryTarget);

impl Key {
    fn new(source: &Source, header: &MapHeader, target: &RecoveryTarget) -> Self {
        Self(
            source.mission_key().clone(),
            header.root.project_id().to_owned(),
            target.clone(),
        )
    }
}

#[derive(Default)]
pub(crate) struct Recovery {
    attempts: HashMap<Key, Attempt>,
    clock: u64,
}

struct Attempt {
    mission: LifecycleTarget,
    revision: u64,
    was_failed: bool,
    outcome: Option<RecoveryOutcome>,
    flight: Option<Receiver<RecoveryOutcome>>,
    touched: u64,
}

impl Attempt {
    fn blocks(&self, header: &MapHeader, mission: &LifecycleTarget) -> bool {
        let revision = header.root.revision;
        self.flight.is_some()
            || match self.outcome {
                Some(RecoveryOutcome::Admitted(confirmed)) => revision <= confirmed,
                Some(RecoveryOutcome::Unconfirmed) => {
                    // The single failed → active journal event is the reopen.
                    // Recovery already used that event's revision for the native
                    // message ID, even if its HTTP reply was lost.
                    let reopened = self.was_failed
                        && header.root.status == Status::Active
                        && self.revision.checked_add(1) == Some(revision);
                    &self.mission != mission || (self.revision != revision && !reopened)
                }
                _ => false,
            }
    }

    fn message(&self, revision: u64) -> Option<(&'static str, bool)> {
        if self.flight.is_some() {
            return Some(("missions.recovery.pending", false));
        }
        let outcome = self.outcome?;
        if self.revision != revision && outcome != RecoveryOutcome::Unconfirmed {
            return None;
        }
        Some((
            match outcome {
                RecoveryOutcome::Admitted(_) => return None,
                RecoveryOutcome::Busy => "missions.recovery.error.busy",
                RecoveryOutcome::UnknownActivity => "missions.recovery.error.unknown",
                RecoveryOutcome::Conflict => "missions.recovery.error.conflict",
                RecoveryOutcome::AlreadyMember => "missions.recovery.error.member",
                RecoveryOutcome::Unconfirmed => "missions.recovery.error.failed",
            },
            true,
        ))
    }
}

impl Panel {
    fn recovery_target(&self, header: &MapHeader) -> Option<RecoveryTarget> {
        let Some(selected) = self
            .selected_task
            .as_ref()
            .filter(|task| task.mission_id == header.root.id)
        else {
            return Some(RecoveryTarget::Coordinator);
        };
        let snapshot = self.detail.snapshot.as_ref()?;
        let task = snapshot
            .tasks
            .find_by_id_or_key(&selected.task_id, &selected.task_key)?;
        Some(RecoveryTarget::Report(task.key.clone()))
    }

    fn recovery_eligible(&self, header: &MapHeader, target: &RecoveryTarget) -> bool {
        let resuming =
            *target == RecoveryTarget::Coordinator && header.root.status == Status::Failed;
        if (header.root.status != Status::Active && !resuming)
            || !matches!(header.root.run_state, None | Some(RunState::Running))
            || header
                .control
                .as_ref()
                .is_some_and(|control| control.pending != 0)
        {
            return false;
        }
        let states = self.observation.actor_states();
        match target {
            RecoveryTarget::Coordinator => {
                let id = header.root.coordinator_session_id();
                let activity = states.get(id).copied();
                (header.lifecycle_target().coordinator_location.is_some()
                    || self.observation.includes_actor(id))
                    && if resuming {
                        matches!(
                            activity,
                            None | Some(ActorState::Unknown | ActorState::IdleWithoutReport)
                        )
                    } else {
                        activity == Some(ActorState::IdleWithoutReport)
                            && !self
                                .observation
                                .row_activity(id)
                                .is_some_and(|row| row.has_working)
                    }
            }
            RecoveryTarget::Report(key) => self
                .detail
                .snapshot
                .as_ref()
                .and_then(|snapshot| snapshot.tasks.find_by_key(key))
                .is_some_and(|task| {
                    task.actor_session_id().is_some_and(|id| {
                        id != header.root.coordinator_session_id()
                            && id != "global"
                            && task.can_recover_report(states.get(id).copied())
                    })
                }),
        }
    }

    fn recovery_ready(&self, source: &Source, header: &MapHeader, owner: &Lifecycle) -> bool {
        self.detail.header_authoritative()
            && owner.idle(source, header)
            && !self.inline_form_open()
            && !self.calendars.busy_mutation()
    }

    pub(crate) fn recover(
        &self,
        occurrence: &str,
        owner: &Lifecycle,
        recovery: &mut Recovery,
        source: &Source,
        target: &RecoveryTarget,
        revision: u64,
    ) {
        let Some((current, header)) = self.control_source(occurrence) else {
            return;
        };
        if &current != source
            || revision != header.root.revision
            || self.recovery_target(header).as_ref() != Some(target)
            || !self.recovery_ready(source, header, owner)
            || !self.recovery_eligible(header, target)
        {
            return;
        }
        let key = Key::new(source, header, target);
        let mission = header.lifecycle_target();
        if recovery
            .attempts
            .get(&key)
            .is_some_and(|attempt| attempt.blocks(header, &mission))
        {
            return;
        }
        let (send, receive) = bounded(1);
        let Some(attempt) = recovery.prepare_slot(
            key,
            mission.clone(),
            revision,
            header.root.status == Status::Failed,
        ) else {
            return;
        };
        if attempt.outcome != Some(RecoveryOutcome::Unconfirmed) {
            attempt.mission = mission.clone();
            attempt.revision = revision;
            attempt.was_failed = header.root.status == Status::Failed;
            attempt.outcome = None;
        }
        attempt.flight = Some(receive);
        let backend = self.backend.clone();
        let wake = self.wake.clone();
        let target = target.clone();
        crate::platform::spawn(async move {
            let outcome = backend.recover_mission(&mission, revision, &target).await;
            if send.send(outcome).await.is_ok() {
                wake();
            }
        });
    }
}

impl Recovery {
    fn evictable_victim(&self) -> Option<Key> {
        self.attempts
            .iter()
            .filter(|(_, attempt)| attempt.flight.is_none())
            .min_by_key(|(_, attempt)| attempt.touched)
            .map(|(key, _)| key.clone())
    }

    fn evict_one(&mut self) -> bool {
        let Some(victim) = self.evictable_victim() else {
            return false;
        };
        self.attempts.remove(&victim);
        true
    }

    fn at_capacity(&self, key: &Key) -> bool {
        !self.attempts.contains_key(key)
            && self.attempts.len() >= CAPACITY
            && self.evictable_victim().is_none()
    }

    fn prepare_slot(
        &mut self,
        key: Key,
        mission: LifecycleTarget,
        revision: u64,
        was_failed: bool,
    ) -> Option<&mut Attempt> {
        if !self.attempts.contains_key(&key) {
            while self.attempts.len() >= CAPACITY {
                if !self.evict_one() {
                    return None;
                }
            }
        }
        self.clock = self.clock.wrapping_add(1);
        let touched = self.clock;
        let attempt = self.attempts.entry(key).or_insert(Attempt {
            mission,
            revision,
            was_failed,
            outcome: None,
            flight: None,
            touched,
        });
        attempt.touched = touched;
        Some(attempt)
    }

    pub(crate) fn poll(&mut self, current: Option<&Source>) -> (bool, bool) {
        let mut finished = false;
        let mut refresh = false;
        for (key, attempt) in &mut self.attempts {
            let Some(result) = attempt
                .flight
                .as_ref()
                .and_then(|flight| flight.try_recv().ok())
            else {
                continue;
            };
            attempt.flight = None;
            // A refusal of a retry only describes that retry. The first
            // admission can still have happened, including before a reopen.
            if attempt.outcome != Some(RecoveryOutcome::Unconfirmed)
                || matches!(result, RecoveryOutcome::Admitted(_))
            {
                attempt.outcome = Some(result);
            }
            finished = true;
            refresh |= current.is_some_and(|source| source.mission_key() == &key.0);
        }
        (finished, refresh)
    }
}

pub(super) type Act = fn(&mut State, &Source, &RecoveryTarget, u64);

pub(crate) fn controls(
    panel: &Panel,
    owner: &Lifecycle,
    recovery: &Recovery,
    occurrence: &str,
    act: Act,
) -> Option<El> {
    let mut staging = panel.toolbar_staging.borrow_mut();
    staging.recovery = None;
    let Some((source, header)) = panel.control_source(occurrence) else {
        return None;
    };
    let target = panel.recovery_target(header)?;
    let revision = header.root.revision;
    let key = Key::new(&source, header, &target);
    let attempt = recovery.attempts.get(&key);
    let feedback = attempt.and_then(|attempt| attempt.message(revision));
    if panel.recovery_eligible(header, &target)
        && !owner.unresolved(&source, header)
        && !owner.busy(&source)
    {
        let coordinator = target == RecoveryTarget::Coordinator;
        staging.recovery = Some(StagedAction {
            glyph: if coordinator {
                &theme::PLAY
            } else {
                &theme::REFRESH_CW
            },
            label: t(if coordinator {
                "missionsPanel.action.recover"
            } else {
                "missions.recovery.report"
            }),
            help: feedback.map(|(key, _)| t(key)),
            disabled: !panel.recovery_ready(&source, header, owner)
                || recovery.at_capacity(&key)
                || attempt
                    .is_some_and(|attempt| attempt.blocks(header, &header.lifecycle_target())),
            focusable_when_disabled: true,
            primary_kind: None,
            press: Rc::new(move |s, tx: &mut Tx| {
                act(s, &source, &target, revision);
                tx.instant();
            }),
        });
    }
    feedback.map(|(key, error)| {
        theme::callout(
            t(key),
            if error {
                CalloutTone::Danger
            } else {
                CalloutTone::Info
            },
            if error { "alert" } else { "status" },
        )
    })
}
