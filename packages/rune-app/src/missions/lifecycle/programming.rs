use codenomad_client::{
    backend::Backend,
    missions::{
        CalendarAction, CalendarOutcome, CalendarView, LifecycleOutcome, LifecycleRequest,
        LifecycleTarget,
    },
};

#[derive(Clone, Debug)]
pub(super) struct Programming {
    pub id: String,
    pub action: CalendarAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Step {
    Discover(CalendarAction),
    PauseCalendar,
    CheckStalePause,
    FinishStalePause,
    Mission,
    ResumeCalendar(u64),
}

pub(super) async fn run(
    backend: &Backend,
    target: &LifecycleTarget,
    request: &LifecycleRequest,
    mut programming: Option<Programming>,
    mut step: Step,
) -> (Step, Option<Programming>, LifecycleOutcome) {
    let mut observation = None;
    if let Step::Discover(action) = step {
        let result = lookup(backend, target, None).await;
        match result {
            Ok(Some(calendar)) => {
                programming = Some(Programming {
                    id: calendar.id.clone(),
                    action,
                });
                observation = Some(calendar);
                step = if action == CalendarAction::Pause {
                    Step::PauseCalendar
                } else {
                    Step::Mission
                };
            }
            Ok(None) => step = Step::Mission,
            Err(()) => return (step, programming, LifecycleOutcome::Rejected),
        }
    }

    if matches!(
        step,
        Step::PauseCalendar | Step::CheckStalePause | Step::FinishStalePause
    ) {
        let settled = if let Some(schedule) = &programming {
            let calendar = match observation {
                Some(calendar) => Some(calendar),
                None => lookup(backend, target, Some(&schedule.id))
                    .await
                    .ok()
                    .flatten(),
            };
            match calendar {
                Some(calendar) if calendar.paused => true,
                Some(_) if step != Step::CheckStalePause => {
                    control_calendar(backend, target, schedule).await
                }
                _ => false,
            }
        } else {
            false
        };
        if !settled {
            return (
                Step::PauseCalendar,
                programming,
                LifecycleOutcome::Unconfirmed,
            );
        }
        if step != Step::PauseCalendar {
            return (Step::Mission, programming, LifecycleOutcome::Rejected);
        }
        step = Step::Mission;
    }

    if step == Step::Mission {
        let outcome = backend
            .control_mission(target, request)
            .await
            .unwrap_or(LifecycleOutcome::Unconfirmed);
        match (
            outcome,
            programming.as_ref().map(|schedule| schedule.action),
        ) {
            (LifecycleOutcome::Acknowledged(revision), Some(CalendarAction::Resume)) => {
                step = Step::ResumeCalendar(revision);
            }
            _ => return (step, programming, outcome),
        }
    }

    if let Step::ResumeCalendar(revision) = step
        && let Some(schedule) = &programming
        && matches!(
            lookup(backend, target, Some(&schedule.id)).await,
            Ok(Some(_))
        )
        && control_calendar(backend, target, schedule).await
    {
        return (
            Step::Mission,
            programming,
            LifecycleOutcome::Acknowledged(revision),
        );
    }
    (step, programming, LifecycleOutcome::Unconfirmed)
}

async fn lookup(
    backend: &Backend,
    target: &LifecycleTarget,
    bound: Option<&str>,
) -> Result<Option<CalendarView>, ()> {
    let list = match backend.mission_calendars(None).await {
        Ok(CalendarOutcome::Ok(list)) => list,
        Ok(CalendarOutcome::RouteUnavailable) if bound.is_none() => return Ok(None),
        _ => return Err(()),
    };
    let mut matching = list
        .into_iter()
        .filter(|row| row.current_mission_id() == Some(target.mission.as_str()));
    let calendar = matching.next();
    if matching.next().is_some()
        || bound.is_some_and(|id| calendar.as_ref().is_none_or(|row| row.id != id))
    {
        return Err(());
    }
    Ok(calendar)
}

async fn control_calendar(
    backend: &Backend,
    target: &LifecycleTarget,
    programming: &Programming,
) -> bool {
    let pause = programming.action == CalendarAction::Pause;
    matches!(
        backend.control_mission_calendar(&programming.id, programming.action, None).await,
        Ok(CalendarOutcome::Ok(list)) if list.iter().any(|row|
            row.id == programming.id && row.current_mission_id() == Some(target.mission.as_str())
                && row.paused == pause)
    )
}
