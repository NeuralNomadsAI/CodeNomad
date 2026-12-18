use super::super::Panel;
use super::{
    Gesture, Lifecycle, LifecycleUpdates, MissionKey, Source, durable, same_or_materialized_target,
};
use codenomad_client::missions::{
    CalendarAction, LifecycleAction, LifecycleOutcome, LifecycleRequest, LifecycleTarget,
    MapHeader, RunState,
};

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
