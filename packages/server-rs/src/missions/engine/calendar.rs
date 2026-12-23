//! Launches Missions from their calendar. Looking at conditions can take long, so it never holds the turns of the
//! agents.
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use codenomad_missions::{Look, Mission, Scheduled, Status, When};
use futures_util::{StreamExt, stream::FuturesUnordered};
use tokio_util::sync::CancellationToken;

use super::{Record, TICK, now, with};
use crate::{Shared, git::signals, host::log_file, missions::v2_compat_calendars::AutomationLive};

pub(super) async fn run(app: Shared, stop: CancellationToken) {
    // A slow condition does not hold the other rules.
    let (mut looks, mut busy) = (FuturesUnordered::new(), HashSet::new());
    loop {
        if let Some(record) = app.missions.get().filter(|_| super::switched_on(&app)) {
            match with(record, |store| store.due(now())).await {
                Ok(due) => {
                    let due = due.into_iter().filter(|(_, rule)| busy.insert(rule.id));
                    looks.extend(due.map(|(mission, rule)| consume(&app, record, mission, rule)));
                }
                Err(err) => log_file::warn("missions", &format!("Mission calendars are waiting: {err}")),
            }
        }
        let next = tokio::time::sleep(TICK);
        tokio::pin!(next);
        loop {
            tokio::select! {
                biased;
                // A rule that was not consumed is due again after the restart.
                _ = stop.cancelled() => return,
                Some(rule) = looks.next() => {
                    busy.remove(&rule);
                }
                _ = &mut next => break,
            }
        }
    }
}

async fn consume(app: &Shared, record: &Record, mission: Mission, rule: Scheduled) -> i64 {
    let look = look(&mission, &rule).await;
    // Switched off meanwhile: it stays due.
    if !super::switched_on(app) {
        return rule.id;
    }
    let (key, id, name) = (rule.id, mission.id, rule.rule.name.clone());
    if let Err(err) = with(record, move |store| store.tick(&rule, look, now())).await {
        log_file::warn("missions", &format!("Schedule {name} of Mission {id} failed: {err}"));
    }
    key
}

async fn look(mission: &Mission, rule: &Scheduled) -> Look {
    if rule.rule.conditions.is_empty() {
        return Look::Changed { seen: vec![], event: None };
    }
    // Nothing would launch: what changed stays news for the next look.
    if mission.status == Status::Running {
        return Look::Unread;
    }
    let (mut seen, mut events) = (vec![], vec![]);
    for (index, condition) in rule.rule.conditions.iter().enumerate() {
        match signals::look(Path::new(&mission.directory), condition, rule.seen.get(index)).await {
            Ok(shown) => {
                seen.push(shown.seen);
                events.extend(shown.event);
            }
            Err(err) => {
                log_file::warn("missions", &format!("Schedule {} of Mission {}: {err}", rule.rule.name, mission.id));
                return Look::Unread;
            }
        }
    }
    match events.is_empty() {
        true => Look::Unchanged { seen },
        false => Look::Changed { seen, event: Some(events.join("; ")) },
    }
}

/// What the calendar view shows of each rule, by the `automationID` of the Mission documents.
pub(in crate::missions) async fn automations(
    record: &Record,
    missions: Vec<String>,
) -> Result<HashMap<String, AutomationLive>, codenomad_missions::Error> {
    with(record, move |store| {
        let mut live = HashMap::new();
        for mission in missions {
            for rule in store.calendar(&mission)? {
                let (When::Cron { tz, .. } | When::Every { tz, .. } | When::At { tz, .. }) = &rule.rule.trigger;
                let outcome = rule.outcome.map(|outcome| serde_json::to_value(outcome)).transpose()?;
                let shown = AutomationLive {
                    tz: tz.clone(),
                    next_due_at: rule.due.and_then(|due| due.try_into().ok()),
                    last_run_at: rule.last.and_then(|last| last.try_into().ok()),
                    last_outcome: outcome.and_then(|outcome| outcome.as_str().map(str::to_owned)),
                    run_count: rule.ticks.try_into().unwrap_or(0),
                };
                live.insert(rule.automation(), shown);
            }
        }
        Ok(live)
    })
    .await
}
