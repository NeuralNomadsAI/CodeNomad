use super::{Lifecycle, Panel, Source, directory::StagedAction, lifecycle::MissionKey};
use crate::{State, strings::t};
use codenomad_client::{
    Receiver, bounded,
    missions::{LifecycleTarget, MapHeader, RecoveryOutcome, RunState, Status},
};
use rune::{El, Tx};
use rune_theme_codenomad::missions::{self as theme, CalloutTone};
use std::{collections::HashMap, rc::Rc};

#[cfg(test)]
mod tests;

const CAPACITY: usize = 64;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct Key(MissionKey, String);

impl Key {
    fn new(source: &Source, header: &MapHeader) -> Self {
        Self(
            source.mission_key().clone(),
            header.root.project_id().to_owned(),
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
                    &self.mission != mission || self.revision != revision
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
    /// Recovery belongs to the Mission itself: a selected task offers none.
    fn task_selected(&self, header: &MapHeader) -> bool {
        self.selected_task
            .as_ref()
            .is_some_and(|task| task.mission_id == header.root.id)
    }

    fn recovery_eligible(&self, header: &MapHeader) -> bool {
        header.root.status == Status::Failed
            && matches!(header.root.run_state, None | Some(RunState::Running))
            && header
                .control
                .as_ref()
                .is_none_or(|control| control.pending == 0)
            && !self.task_selected(header)
            && (header.lifecycle_target().coordinator_location.is_some()
                || self
                    .observation
                    .includes_actor(header.root.coordinator_session_id()))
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
        revision: u64,
    ) {
        let Some((current, header)) = self.control_source(occurrence) else {
            return;
        };
        if &current != source
            || revision != header.root.revision
            || !self.recovery_ready(source, header, owner)
            || !self.recovery_eligible(header)
        {
            return;
        }
        let key = Key::new(source, header);
        let mission = header.lifecycle_target();
        if recovery
            .attempts
            .get(&key)
            .is_some_and(|attempt| attempt.blocks(header, &mission))
        {
            return;
        }
        let (send, receive) = bounded(1);
        let Some(attempt) = recovery.prepare_slot(key, mission.clone(), revision) else {
            return;
        };
        if attempt.outcome != Some(RecoveryOutcome::Unconfirmed) {
            attempt.mission = mission.clone();
            attempt.revision = revision;
            attempt.outcome = None;
        }
        attempt.flight = Some(receive);
        let backend = self.backend.clone();
        let wake = self.wake.clone();
        crate::platform::spawn(async move {
            let outcome = backend.recover_mission(&mission, revision).await;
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

pub(super) type Act = fn(&mut State, &Source, u64);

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
    if panel.task_selected(header) {
        return None;
    }
    let revision = header.root.revision;
    let key = Key::new(&source, header);
    let attempt = recovery.attempts.get(&key);
    let feedback = attempt.and_then(|attempt| attempt.message(revision));
    if panel.recovery_eligible(header) && !owner.unresolved(&source, header) && !owner.busy(&source)
    {
        staging.recovery = Some(StagedAction {
            glyph: &theme::PLAY,
            label: t("missionsPanel.action.recover"),
            help: feedback.map(|(key, _)| t(key)),
            disabled: !panel.recovery_ready(&source, header, owner)
                || recovery.at_capacity(&key)
                || attempt
                    .is_some_and(|attempt| attempt.blocks(header, &header.lifecycle_target())),
            focusable_when_disabled: true,
            primary_kind: None,
            press: Rc::new(move |s, tx: &mut Tx| {
                act(s, &source, revision);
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
