use super::{
    CAPACITY, Intent, Lifecycle, Source, durable, is_current_source, remember_feedback,
    same_or_materialized_target,
};
use codenomad_client::missions::{LifecycleAction, MapHeader, RunState, Status};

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

    pub(super) fn release_durable_intent(&mut self, source: &Source, header: &MapHeader) {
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

    pub(super) fn set_feedback(&mut self, source: &Source, label: &'static str) {
        remember_feedback(&mut self.feedback, &source.mission, &source.target, label);
    }
}
