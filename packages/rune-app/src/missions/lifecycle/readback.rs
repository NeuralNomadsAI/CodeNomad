use super::{Lifecycle, Source, is_current_source, programming::Step, same_or_materialized_target};
use codenomad_client::missions::{
    CalendarAction, ControlReceipt, LifecycleAction, LifecycleRequest, MapHeader, RunState, Status,
};

impl Lifecycle {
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
}

fn completed(receipt: &ControlReceipt, request: &LifecycleRequest) -> bool {
    receipt.matches(request)
        && receipt.pending == 0
        && receipt.unconfirmed_receipts == 0
        && receipt.completed_revision.is_some()
}
