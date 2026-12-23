use super::{
    RunState, Status,
    codec::decode_row,
    detail::DetailRead,
    directory::{DirectoryChanged, PageRead, Source, Verified, digest_id, panel_id},
    model::Window,
};
use crate::{backend::Backend, history::Result};
use serde::{Deserialize, de::IgnoredAny};
use serde_json::{Value, json};
use std::collections::HashSet;

const ACTORS: u64 = 160;
const MAX: u64 = (1 << 53) - 1;

/// An exact pending native request, independent of the Mission that displays it.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct RequestIdentity {
    pub session_id: String,
    pub id: String,
    pub form: bool,
}

#[derive(Clone, Debug)]
pub struct MissionQuestion {
    pub request: RequestIdentity,
    /// Direct coordinator child that asks.
    pub coordinator_child: String,
}

/// What the native session state says about a Mission actor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActorState {
    Running,
    Permission,
    Form,
    Unknown,
}

pub struct Activity {
    pub revision: u64,
    pub observed_at: f64,
    pub window: Window,
    pub actors: Vec<Actor>,
}

pub struct Actor {
    pub session_id: String,
    pub title: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    context: Context,
    // Always answered empty; the panel reads native session state itself.
    #[serde(rename = "coverage")]
    _coverage: IgnoredAny,
    #[serde(rename = "requests")]
    _requests: IgnoredAny,
    #[serde(rename = "activity")]
    _activity: IgnoredAny,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Context {
    id: String,
    #[serde(rename = "projectID")]
    project_id: String,
    revision: u64,
    #[serde(rename = "status")]
    _status: Status,
    #[serde(rename = "runState")]
    _run_state: Option<RunState>,
    coordinator_session_id: String,
    actors: Vec<ContextActor>,
    actor_page: Window,
    #[serde(rename = "discardedEvents")]
    _discarded_events: IgnoredAny,
    #[serde(rename = "controlUnavailable")]
    _control_unavailable: IgnoredAny,
    #[serde(rename = "notificationUnavailable")]
    _notification_unavailable: IgnoredAny,
    #[serde(rename = "cleanupUnavailable")]
    _cleanup_unavailable: IgnoredAny,
    #[serde(rename = "control")]
    _control: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContextActor {
    session_id: String,
    title: String,
    location: Location,
    #[serde(rename = "reportOwed")]
    _report_owed: IgnoredAny,
    #[serde(rename = "callOpen")]
    _call_open: IgnoredAny,
    #[serde(default, rename = "taskContext")]
    _task_context: IgnoredAny,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Location {
    directory: String,
    #[serde(rename = "workspaceID")]
    workspace_id: Option<String>,
}

impl Backend {
    pub fn mission_activity(
        &self,
        project: &str,
        mission: &str,
        offset: u64,
        order: Option<&str>,
    ) -> Result<DetailRead<Activity>> {
        if offset > MAX || order.is_some_and(|id| !digest_id(id)) {
            return invalid();
        }
        let mut selector = json!({"source":"activity","missionID":mission,"actorOffset":offset});
        if let Some(order) = order {
            selector["actorOrder"] = json!(order);
        }
        let read = PageRead::selected(self, project, Source::Activity, mission, selector)?;
        let mission = mission.to_owned();
        let order = order.map(str::to_owned);
        Ok(DetailRead {
            read,
            decode: Box::new(move |page| decode(page, &mission, offset, order.as_deref())),
        })
    }
}

fn decode(page: Verified, mission: &str, offset: u64, order: Option<&str>) -> Result<Activity> {
    let row: Observation = decode_row(&page)?;
    let ctx = row.context;
    let window = ctx.actor_page;
    if order.is_some_and(|order| order != window.order) {
        return Err(DirectoryChanged.into());
    }
    if ctx.id != mission
        || ctx.project_id != page.project
        || Some(ctx.revision) != page.revision
        || !panel_id(&ctx.coordinator_session_id)
        || !digest_id(&window.order)
        || window.total > MAX
        || window.offset != offset.min(window.total)
        || window.end != (window.offset + ACTORS).min(window.total)
        || ctx.actors.len() as u64 != window.end - window.offset
    {
        return invalid();
    }
    let roots: HashSet<_> = ctx
        .actors
        .iter()
        .map(|actor| actor.session_id.as_str())
        .collect();
    if roots.len() != ctx.actors.len() || ctx.actors.iter().any(|actor| !actor.valid()) {
        return invalid();
    }
    let actors = ctx
        .actors
        .iter()
        .map(|actor| Actor {
            session_id: actor.session_id.clone(),
            title: actor.title.clone(),
        })
        .collect();
    Ok(Activity {
        revision: ctx.revision,
        observed_at: page.observed_at.ok_or("missing Mission observation time")?,
        window,
        actors,
    })
}

impl ContextActor {
    fn valid(&self) -> bool {
        panel_id(&self.session_id)
            && self.title.encode_utf16().count() <= 240
            && (1..=20_000).contains(&self.location.directory.encode_utf16().count())
            && self.location.workspace_id.as_deref().is_none_or(panel_id)
    }
}

fn invalid<T>() -> Result<T> {
    Err("invalid Mission activity observation".into())
}

#[cfg(test)]
mod tests;
