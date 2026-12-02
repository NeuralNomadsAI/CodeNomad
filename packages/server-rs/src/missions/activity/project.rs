//! Display-only activity of declared actors (reference `projectMissionActivity`
//! in `missions/activity.ts` and `projectMissionFamily` in
//! `missions/mission-family-projection.ts`). Never authority.
use super::family::family;
use super::native::{Fail, Loc, Observer, Session, Tree, same, truthy};
use super::ojson::J;
use std::{
    collections::{HashMap, HashSet},
    time::Duration,
};
use tokio::time::Instant;

const READ_CONCURRENCY: usize = 4;
const ACTIVE_DESCENDANT_PROBE: Duration = Duration::from_secs(5);
const ANCESTRY_READS: i64 = 128;

#[derive(Clone, Debug)]
pub struct TaskCtx {
    pub invalid: bool,
    pub task_key: Option<String>,
    pub parent: Option<String>,
}
#[derive(Clone, Debug)]
pub struct Actor {
    pub session: String,
    pub location: Loc,
}
/// One persisted context as the observation reads it (tasks absent: actor evidence decides).
#[derive(Clone, Debug)]
pub struct Mission {
    pub id: String,
    pub project: String,
    pub status: String,
    pub run_state: Option<String>,
    pub control_unavailable: bool,
    pub pausing_control: bool,
    pub actors: Vec<Actor>,
    pub report_owed: HashSet<String>,
    pub call_open: HashSet<String>,
    pub task_contexts: HashMap<String, TaskCtx>,
}
impl Mission {
    /// From a context already validated by `context::context`.
    pub fn read(c: &J) -> Option<Mission> {
        let text = |v: &J, k: &str| v.get(k).and_then(J::str).map(str::to_owned);
        let mut m = Mission {
            id: text(c, "id")?,
            project: text(c, "projectID")?,
            status: text(c, "status")?,
            run_state: text(c, "runState"),
            control_unavailable: c.get("controlUnavailable")?.bool()?,
            pausing_control: c.get("control").is_some_and(|k| {
                k.get("action").and_then(J::str) == Some("pause") && k.get("graceful") == Some(&J::Bool(true))
            }),
            actors: Vec::new(),
            report_owed: HashSet::new(),
            call_open: HashSet::new(),
            task_contexts: HashMap::new(),
        };
        for a in c.get("actors")?.arr()? {
            let session = text(a, "sessionId")?;
            if a.get("reportOwed")?.bool()? {
                m.report_owed.insert(session.clone());
            }
            if a.get("callOpen")?.bool()? {
                m.call_open.insert(session.clone());
            }
            if let Some(t) = a.get("taskContext") {
                m.task_contexts.insert(
                    session.clone(),
                    TaskCtx { invalid: t.get("invalid")?.bool()?, task_key: text(t, "taskKey"), parent: text(t, "parentSessionID") },
                );
            }
            m.actors.push(Actor { session, location: Loc::read(a.get("location"))? });
        }
        Some(m)
    }
    /// Reference `missionIsRunning` (contexts carry no document).
    fn running(&self) -> bool {
        !self.control_unavailable && self.status == "active" && matches!(self.run_state.as_deref(), None | Some("running"))
    }
    fn rank(&self) -> u8 {
        let pausing = self.status == "active"
            && !self.control_unavailable
            && self.run_state.as_deref() == Some("paused")
            && self.pausing_control;
        if self.running() || pausing {
            2
        } else if self.status == "active" {
            1
        } else {
            0
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub session: String,
    pub parent: Option<String>,
    pub actor: String,
    pub task_key: Option<String>,
    pub declared: bool,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Family {
    pub state: &'static str,
    pub members: Vec<Member>,
}
impl Family {
    pub(super) fn unknown() -> Family {
        Family { state: "unknown", members: Vec::new() }
    }
}
#[derive(Debug)]
pub struct Observed {
    pub mission: String,
    pub actors: Vec<(String, &'static str)>,
    pub family: Family,
}
/// Reference `MissionObservedRequests`, emitted only after the final fence.
#[derive(Debug)]
pub struct Requests {
    pub location: Loc,
    pub owned: Vec<String>,
    pub forms: Vec<J>,
    pub permissions: Vec<J>,
    pub forms_observed: bool,
    pub permissions_observed: bool,
}
#[derive(Debug)]
pub struct Projection {
    pub generated_at: u64,
    pub missions: Vec<Observed>,
    pub requests: Vec<Requests>,
}

#[derive(Default, Debug)]
struct ActorRead {
    owned: bool,
    session: Option<Session>,
    inbox: Option<usize>,
    tree: Option<Tree>,
    missing: bool,
    failed: bool,
    family_failed: bool,
    active_descendant: bool,
}
#[derive(Debug)]
struct LocationRead {
    shells: Vec<J>,
    forms: Vec<J>,
    permissions: Vec<J>,
    forms_observed: bool,
    permissions_observed: bool,
    failed: bool,
}

/// A read actor root: same project, identity and Location as a declared actor.
fn admitted<'a>(session: &Session, id: &str, project: &str, mut declared: impl Iterator<Item = &'a Actor>) -> bool {
    session.project.as_deref() == Some(project)
        && session.id == id
        && declared.any(|a| a.session == session.id && same(Some(&a.location), session.location.as_ref()))
}

/// Reference `readBounded`: four workers take the next index; results keep item order.
async fn bounded<R, F, Fut>(count: usize, read: F) -> Vec<R>
where
    F: Fn(usize) -> Fut,
    Fut: Future<Output = R>,
{
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results = std::sync::Mutex::new((0..count).map(|_| None).collect::<Vec<Option<R>>>());
    let worker = || async {
        loop {
            let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if i >= count {
                break;
            }
            let value = read(i).await;
            results.lock().unwrap()[i] = Some(value);
        }
    };
    futures_util::future::join_all((0..READ_CONCURRENCY.min(count)).map(|_| worker())).await;
    results.into_inner().unwrap().into_iter().map(|r| r.expect("read")).collect()
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn unknown(missions: &[Mission]) -> Projection {
    Projection {
        generated_at: now_ms(),
        missions: missions
            .iter()
            .map(|m| Observed {
                mission: m.id.clone(),
                actors: m.actors.iter().map(|a| (a.session.clone(), "unknown")).collect(),
                family: Family::unknown(),
            })
            .collect(),
        requests: Vec::new(),
    }
}

fn session_of(item: &J) -> &str {
    item.get("sessionID").and_then(J::str).unwrap_or_default()
}
/// Reference `runningMissionShellRelation`.
fn shell_relation(shell: &J, family: &Tree) -> &'static str {
    if shell.get("status").and_then(J::str) != Some("running") {
        return "unrelated";
    }
    match shell.get("metadata").and_then(|m| m.get("sessionID")).and_then(J::str) {
        Some(id) if !id.trim().is_empty() => {
            if family.has(id) {
                "related"
            } else {
                "unrelated"
            }
        }
        _ => "unknown",
    }
}

async fn read_location(obs: &Observer<'_>, location: &Loc) -> LocationRead {
    let mut query = vec![("location[directory]", location.directory.as_str())];
    if let Some(w) = location.workspace.as_deref() {
        query.push(("location[workspaceID]", w));
    }
    let list = |path: &'static str| {
        let query = query.clone();
        async move {
            obs.observe(async {
                let v = obs.get(path, &query, 8 * 1024 * 1024, obs.deadline).await?;
                let data = v.get("data").and_then(J::arr).ok_or(Fail::Other)?.to_vec();
                let directory = v.get("location").and_then(|l| l.get("directory")).and_then(J::str).map(str::to_owned);
                Ok((data, directory))
            })
            .await
        }
    };
    let shells = list("/api/shell").await;
    let forms = list("/api/form").await;
    let permissions = list("/api/permission/request").await;
    let here = |r: &Result<(Vec<J>, Option<String>), Fail>| {
        r.as_ref().is_ok_and(|(_, d)| d.as_deref() == Some(location.directory.as_str()))
    };
    let failed = [&shells, &forms, &permissions].iter().any(|r| !here(r));
    let (forms_observed, permissions_observed) = (here(&forms), here(&permissions));
    let data = |r: Result<(Vec<J>, Option<String>), Fail>| r.map(|(d, _)| d).unwrap_or_default();
    LocationRead {
        shells: data(shells),
        forms: data(forms),
        permissions: data(permissions),
        forms_observed,
        permissions_observed,
        failed,
    }
}

async fn actor_above(
    obs: &Observer<'_>,
    session_id: &str,
    actors: &HashSet<String>,
    parents: &mut HashMap<String, Option<String>>,
    budget: &mut i64,
) -> Option<String> {
    let mut seen = HashSet::new();
    let mut cursor = (session_id != "global" && !session_id.is_empty()).then(|| session_id.to_owned());
    while let Some(id) = cursor.clone() {
        if actors.contains(&id) || !seen.insert(id.clone()) {
            break;
        }
        if !parents.contains_key(&id) {
            if let Some(kept) = obs.cache.parent(&obs.endpoint, &id) {
                parents.insert(id.clone(), kept);
            } else {
                if *budget <= 0 {
                    return None;
                }
                *budget -= 1;
                let epoch = obs.cache.current_epoch(&obs.endpoint);
                let parent = match obs.observe(obs.session(&id, obs.deadline)).await {
                    Ok(s) => {
                        let parent = Session::read(&s).parent;
                        obs.cache.keep_parent(&obs.endpoint, &id, parent.clone(), epoch);
                        parent
                    }
                    Err(_) => None,
                };
                parents.insert(id.clone(), parent);
            }
        }
        cursor = parents.get(&id).cloned().flatten();
    }
    cursor.filter(|id| actors.contains(id))
}

pub async fn project(obs: &Observer<'_>, project_id: &str, missions: &[Mission]) -> Projection {
    if !obs.assert() {
        return unknown(missions);
    }
    // Running (and gracefully pausing), then other active missions, stable.
    let mut sorted: Vec<&Mission> = missions.iter().collect();
    sorted.sort_by_key(|m| std::cmp::Reverse(m.rank()));
    let occurrences: Vec<(&Mission, &Actor)> = sorted.iter().flat_map(|m| m.actors.iter().map(move |a| (*m, a))).collect();
    let mut seen = HashSet::new();
    let actor_ids: Vec<String> =
        occurrences.iter().filter(|(_, a)| seen.insert(a.session.clone())).map(|(_, a)| a.session.clone()).collect();
    let mut missing_reports = HashSet::new();
    let mut unsettled = HashSet::new();
    for (m, a) in &occurrences {
        if m.report_owed.contains(&a.session) {
            missing_reports.insert((m.id.clone(), a.session.clone()));
        }
        if m.call_open.contains(&a.session) {
            unsettled.insert((m.id.clone(), a.session.clone()));
        }
    }
    let working: HashSet<String> = missing_reports.iter().chain(unsettled.iter()).map(|(_, s)| s.clone()).collect();
    // Actors belonging only to completed missions with no open reports or calls skip
    // recursive session.list family walks; own activity, own forms/permissions and
    // active-descendant probes still observe them without O(tree) fan-out. A pending
    // request that descends from such an actor walks its family after all.
    let mut walk_family: HashSet<String> = occurrences
        .iter()
        .filter(|(m, a)| {
            let key = (m.id.clone(), a.session.clone());
            m.status != "completed" || missing_reports.contains(&key) || unsettled.contains(&key)
        })
        .map(|(_, a)| a.session.clone())
        .collect();
    // The route admits at most MISSION_ACTIVITY_ACTORS declared actors, so the
    // reference's actor prioritisation and family-size budgets never apply here.

    let tree_epoch = obs.cache.current_epoch(&obs.endpoint);
    let mut reads: Vec<(String, ActorRead)> = bounded(actor_ids.len(), |i| {
        let id = &actor_ids[i];
        async move {
            if obs.cache.is_missing(&obs.endpoint, id) {
                return (id.clone(), ActorRead { missing: true, ..Default::default() });
            }
            let read = match obs.observe(obs.session(id, obs.deadline)).await {
                Ok(s) => ActorRead { session: Some(Session::read(&s)), ..Default::default() },
                Err(Fail::Missing) => {
                    obs.cache.mark_missing(&obs.endpoint, id);
                    ActorRead { missing: true, ..Default::default() }
                }
                Err(Fail::Other) => ActorRead { failed: true, ..Default::default() },
            };
            (id.clone(), read)
        }
    })
    .await;

    // Owned location, same project/identity/location as a declared actor.
    let occurrences = &occurrences;
    let owned_outcomes: Vec<Option<bool>> = bounded(reads.len(), |i| {
        let (id, read) = &reads[i];
        async move {
            let session = read.session.as_ref().filter(|_| !read.failed)?;
            let owned = match session.location.as_ref() {
                Some(l) => obs.observe(async { Ok(obs.owns(l).await) }).await.unwrap_or(false),
                None => false,
            };
            Some(owned && admitted(session, id, project_id, occurrences.iter().map(|(_, a)| *a)))
        }
    })
    .await;
    let mut authorized: Vec<Loc> = Vec::new();
    for ((_, read), outcome) in reads.iter_mut().zip(owned_outcomes) {
        match outcome {
            None => {}
            Some(false) => read.failed = true,
            Some(true) => {
                let location = read.session.as_ref().and_then(|s| s.location.clone()).expect("owned location");
                if !authorized.iter().any(|l| l.key() == location.key()) {
                    authorized.push(location);
                }
                read.owned = true;
            }
        }
    }

    // Read locations before family walks so a pending request descending from an
    // unwalked (completed-only) actor promotes that actor into `walk_family`.
    let locations: HashMap<String, LocationRead> = bounded(authorized.len(), |i| {
        let l = &authorized[i];
        async move { (l.key(), read_location(obs, l).await) }
    })
    .await
    .into_iter()
    .collect();

    let unwalked: HashSet<String> = reads
        .iter()
        .filter(|(id, read)| read.owned && !walk_family.contains(id))
        .map(|(id, _)| id.clone())
        .collect();
    if !unwalked.is_empty() {
        let mut parents: HashMap<String, Option<String>> = HashMap::new();
        let mut budget = ANCESTRY_READS;
        for resources in locations.values() {
            if resources.failed {
                continue;
            }
            for item in resources.forms.iter().chain(&resources.permissions) {
                let sid = session_of(item);
                if sid.is_empty() || unwalked.contains(sid) {
                    continue;
                }
                if let Some(actor) = actor_above(obs, sid, &unwalked, &mut parents, &mut budget).await {
                    walk_family.insert(actor);
                }
            }
        }
    }

    let walk_family = &walk_family;
    let family_outcomes: Vec<Option<Option<Result<Tree, Fail>>>> = bounded(reads.len(), |i| {
        let (id, read) = &reads[i];
        async move {
            if !read.owned {
                return None;
            }
            let session = read.session.as_ref()?;
            if !walk_family.contains(id) {
                return Some(None);
            }
            if let Some(kept) = obs.cache.tree(&obs.endpoint, session, Instant::now()) {
                return Some(Some(if obs.assert() { Ok(kept) } else { Err(Fail::Other) }));
            }
            let result = obs.family(session).await;
            if let Ok(ref tree) = result {
                obs.cache.keep_tree(&obs.endpoint, session.clone(), tree.clone(), tree_epoch, Instant::now());
            }
            Some(Some(result))
        }
    })
    .await;
    for ((_, read), outcome) in reads.iter_mut().zip(family_outcomes) {
        match outcome {
            None => {}
            Some(None) => read.family_failed = true,
            Some(Some(Ok(tree))) => read.tree = Some(tree),
            Some(Some(Err(_))) => {
                read.failed = true;
                read.family_failed = true;
            }
        }
    }

    let active: Option<Vec<(String, J)>> = obs
        .observe(async {
            let v = obs.get("/api/session/active", &[], 1024 * 1024, obs.deadline).await?;
            v.get("data").and_then(J::obj).map(<[_]>::to_vec).ok_or(Fail::Other)
        })
        .await
        .ok();
    let is_active = |id: &str| active.as_ref().is_some_and(|a| a.iter().any(|(k, v)| k == id && truthy(v)));

    // Queued input decides only for an actor owing a report or with an open call
    // that no request, run or background work already describes.
    let needs_inbox = |id: &str, read: &ActorRead| -> bool {
        let (Some(tree), Some(session)) = (read.tree.as_ref(), read.session.as_ref()) else {
            return false;
        };
        if !working.contains(id) || active.is_none() {
            return false;
        }
        let Some(resources) = session.location.as_ref().and_then(|l| locations.get(&l.key())).filter(|r| !r.failed) else {
            return false;
        };
        let related = |s: &str| s == "global" || tree.has(s);
        if resources.permissions.iter().chain(&resources.forms).any(|i| related(session_of(i))) {
            return false;
        }
        if tree.order.iter().any(|m| is_active(m)) {
            return false;
        }
        !resources.shells.iter().any(|s| shell_relation(s, tree) == "related")
    };
    let mut inbox_ids: Vec<String> = Vec::new();
    for (id, read) in &reads {
        if needs_inbox(id, read) {
            for member in &read.tree.as_ref().unwrap().order {
                if !inbox_ids.contains(member) {
                    inbox_ids.push(member.clone());
                }
            }
        }
    }
    let inboxes: HashMap<String, usize> = bounded(inbox_ids.len(), |i| {
        let id = &inbox_ids[i];
        async move {
            let result = obs
                .observe(async {
                    let path = format!("/api/session/{}/inbox", super::native::component(id).ok_or(Fail::Other)?);
                    let v = obs.get(&path, &[], 2 * 1024 * 1024, obs.deadline).await?;
                    v.get("data").and_then(J::arr).map(<[_]>::len).ok_or(Fail::Other)
                })
                .await;
            (id.clone(), result)
        }
    })
    .await
    .into_iter()
    .filter_map(|(id, r)| r.ok().map(|n| (id, n)))
    .collect();
    let needs: Vec<bool> = reads.iter().map(|(id, read)| needs_inbox(id, read)).collect();
    for ((_, read), needed) in reads.iter_mut().zip(needs) {
        let Some(tree) = read.tree.as_ref() else { continue };
        if !needed {
            read.inbox = Some(0);
        } else if tree.order.iter().any(|m| !inboxes.contains_key(m)) {
            read.failed = true;
        } else {
            read.inbox = Some(tree.order.iter().map(|m| inboxes[m]).sum());
        }
    }

    // Oversized families: probe ancestry for an active descendant, one shared budget.
    if let Some(active) = active.as_ref() {
        let probe = obs.deadline.min(Instant::now() + ACTIVE_DESCENDANT_PROBE);
        let mut parents = HashMap::new();
        let mut budget = ANCESTRY_READS;
        for (id, read) in reads.iter_mut() {
            if !read.family_failed || is_active(id) {
                continue;
            }
            let found = obs.observe(obs.active_descendant(id, active, &mut parents, &mut budget, probe)).await;
            read.active_descendant = found == Ok(true);
        }
    }

    // Overlapping families must agree on every native identity.
    let mut conflicts = HashSet::new();
    let mut identities: Vec<(String, Session, Vec<String>)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for (root, read) in &reads {
        if read.failed || read.tree.is_none() {
            continue;
        }
        for (id, session) in read.tree.as_ref().unwrap().iter() {
            match index.get(id) {
                Some(&i) => {
                    let prior = &mut identities[i];
                    if !prior.2.contains(root) {
                        prior.2.push(root.clone());
                    }
                    if prior.1.parent != session.parent
                        || prior.1.project != session.project
                        || !same(prior.1.location.as_ref(), session.location.as_ref())
                    {
                        conflicts.insert(id.clone());
                    }
                }
                None => {
                    index.insert(id.clone(), identities.len());
                    identities.push((id.clone(), session.clone(), vec![root.clone()]));
                }
            }
        }
    }
    let position: HashMap<String, usize> = reads.iter().enumerate().map(|(i, (id, _))| (id.clone(), i)).collect();
    for id in &conflicts {
        for root in identities[index[id]].2.clone() {
            reads[position[&root]].1.failed = true;
        }
    }
    for i in 0..reads.len() {
        if reads[i].1.failed || reads[i].1.tree.is_none() {
            continue;
        }
        let tree = reads[i].1.tree.clone().unwrap();
        for (id, session) in tree.iter() {
            if let Some(&j) = position.get(id) {
                let direct = &reads[j].1;
                if !direct.session.as_ref().is_some_and(|d| {
                    d.id == *id
                        && d.parent == session.parent
                        && d.project == session.project
                        && same(d.location.as_ref(), session.location.as_ref())
                }) {
                    reads[i].1.failed = true;
                }
            }
        }
        for (_, session, _) in &identities {
            if session.parent.as_ref().is_some_and(|p| tree.has(p)) && !tree.has(&session.id) {
                reads[i].1.failed = true;
                for root in identities[index[&session.id]].2.clone() {
                    reads[position[&root]].1.failed = true;
                }
            }
        }
    }
    let mut trees: HashMap<String, Tree> = HashMap::new();
    for (id, read) in &reads {
        let location_ok = read
            .session
            .as_ref()
            .and_then(|s| s.location.as_ref())
            .and_then(|l| locations.get(&l.key()))
            .is_some_and(|r| !r.failed);
        if !read.failed && read.session.is_some() && location_ok {
            if let Some(tree) = &read.tree {
                trees.insert(id.clone(), tree.clone());
            }
        }
    }
    if !obs.assert() {
        return unknown(missions);
    }
    let reads: HashMap<String, ActorRead> = reads.into_iter().collect();
    let projection = Projection {
        generated_at: now_ms(),
        missions: missions
            .iter()
            .map(|m| Observed {
                mission: m.id.clone(),
                family: family(m, &trees, active.is_some()),
                actors: m
                    .actors
                    .iter()
                    .map(|a| (a.session.clone(), state(m, a, reads.get(&a.session), &locations, active.is_some(), &is_active, &missing_reports, &unsettled)))
                    .collect(),
            })
            .collect(),
        requests: authorized
            .iter()
            .filter_map(|l| {
                let r = locations.get(&l.key())?;
                Some(Requests {
                    location: l.clone(),
                    owned: actor_ids
                        .iter()
                        .filter(|id| {
                            reads[*id].owned
                                && reads[*id].session.as_ref().and_then(|s| s.location.as_ref()).map(Loc::key) == Some(l.key())
                        })
                        .cloned()
                        .collect(),
                    forms: r.forms.clone(),
                    permissions: r.permissions.clone(),
                    forms_observed: r.forms_observed,
                    permissions_observed: r.permissions_observed,
                })
            })
            .collect(),
    };
    if !obs.assert() {
        return unknown(missions);
    }
    projection
}

#[allow(clippy::too_many_arguments)]
fn state(
    m: &Mission,
    actor: &Actor,
    read: Option<&ActorRead>,
    locations: &HashMap<String, LocationRead>,
    active_ok: bool,
    is_active: &dyn Fn(&str) -> bool,
    missing_reports: &HashSet<(String, String)>,
    unsettled: &HashSet<(String, String)>,
) -> &'static str {
    let Some(read) = read else { return "unknown" };
    if read.missing {
        return "missing";
    }
    let resources = |s: &Session| s.location.as_ref().and_then(|l| locations.get(&l.key())).filter(|r| !r.failed);
    let here = |s: &Session| same(s.location.as_ref(), Some(&actor.location));
    // An oversized family is still positive evidence of ongoing work.
    if let Some(session) = read.session.as_ref().filter(|s| read.family_failed && active_ok && here(s)) {
        let own = |i: &J| session_of(i) == actor.session || session_of(i) == "global";
        if let Some(r) = resources(session) {
            if r.permissions.iter().any(own) {
                return "permission";
            }
            if r.forms.iter().any(own) {
                return "form";
            }
        }
        if is_active(&actor.session) {
            return "running";
        }
        if read.active_descendant {
            return "background";
        }
    }
    let (Some(session), Some(inbox), Some(tree)) = (read.session.as_ref(), read.inbox, read.tree.as_ref()) else {
        return "unknown";
    };
    if read.failed || !active_ok || !here(session) {
        return "unknown";
    }
    let Some(r) = resources(session) else { return "unknown" };
    let key = (m.id.clone(), actor.session.clone());
    let relations: Vec<&str> = r.shells.iter().map(|s| shell_relation(s, tree)).collect();
    let related = |i: &J| session_of(i) == "global" || tree.has(session_of(i));
    if r.permissions.iter().any(related) {
        "permission"
    } else if r.forms.iter().any(related) {
        "form"
    } else if is_active(&actor.session) {
        "running"
    } else if tree.order.iter().any(|id| *id != actor.session && is_active(id)) || relations.contains(&"related") {
        "background"
    } else if (missing_reports.contains(&key) || unsettled.contains(&key)) && inbox > 0 {
        "queued"
    } else if relations.contains(&"unknown") || unsettled.contains(&key) {
        "unknown"
    } else if missing_reports.contains(&key) {
        "idle-without-report"
    } else {
        "unknown"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc() -> Loc {
        Loc { directory: "D:\\p".into(), workspace: None }
    }
    fn session(id: &str, parent: Option<&str>) -> Session {
        Session { id: id.into(), parent: parent.map(Into::into), project: Some("p".into()), location: Some(loc()) }
    }
    fn mission(actors: &[&str]) -> Mission {
        Mission {
            id: "m".into(),
            project: "p".into(),
            status: "active".into(),
            run_state: None,
            control_unavailable: false,
            pausing_control: false,
            actors: actors.iter().map(|a| Actor { session: (*a).into(), location: loc() }).collect(),
            report_owed: HashSet::from(["root".to_owned()]),
            call_open: HashSet::new(),
            task_contexts: HashMap::from([("child".to_owned(), TaskCtx { invalid: false, task_key: Some("t1".into()), parent: Some("root".into()) })]),
        }
    }
    fn tree(rows: &[Session]) -> Tree {
        let mut t = Tree::default();
        for r in rows {
            t.insert(r.clone());
        }
        t
    }

    #[test]
    fn family_joins_declared_and_ordinary_members() {
        let root = tree(&[session("root", None), session("child", Some("root")), session("helper", Some("child"))]);
        let child = tree(&[session("child", Some("root")), session("helper", Some("child"))]);
        let trees = HashMap::from([("root".to_owned(), root), ("child".to_owned(), child)]);
        let f = family(&mission(&["root", "child"]), &trees, true);
        assert_eq!(f.state, "observed");
        let rows: Vec<_> = f.members.iter().map(|m| (m.session.as_str(), m.actor.as_str(), m.task_key.as_deref(), m.declared)).collect();
        assert_eq!(rows, [("root", "root", None, true), ("child", "child", Some("t1"), true), ("helper", "child", Some("t1"), false)]);
        // A declared child absent from its parent's complete catalogue clears the membership.
        let lone = HashMap::from([("root".to_owned(), tree(&[session("root", None)])), ("child".to_owned(), tree(&[session("child", Some("root"))]))]);
        assert_eq!(family(&mission(&["root", "child"]), &lone, true), Family::unknown());
        assert_eq!(family(&mission(&["root"]), &HashMap::new(), true), Family::unknown());
    }

    #[test]
    fn foreign_actor_locations_are_refused() {
        let m = mission(&["root"]);
        let ok = session("root", None);
        assert!(admitted(&ok, "root", "p", m.actors.iter()));
        let moved = Session { location: Some(Loc { directory: "D:\\other".into(), workspace: None }), ..ok.clone() };
        assert!(!admitted(&moved, "root", "p", m.actors.iter()));
        let selector = Session { location: Some(Loc { directory: "D:\\p".into(), workspace: Some("w".into()) }), ..ok.clone() };
        assert!(!admitted(&selector, "root", "p", m.actors.iter()));
        assert!(!super::super::native::ownable(selector.location.as_ref().unwrap()));
        assert!(!admitted(&Session { project: Some("q".into()), ..ok.clone() }, "root", "p", m.actors.iter()));
        assert!(!admitted(&Session { id: "other".into(), ..ok.clone() }, "root", "p", m.actors.iter()));
        assert!(!admitted(&Session { location: None, ..ok }, "root", "p", m.actors.iter()));
    }

    fn resources(permissions: Vec<J>, forms: Vec<J>, shells: Vec<J>) -> HashMap<String, LocationRead> {
        HashMap::from([(loc().key(), LocationRead { shells, forms, permissions, forms_observed: true, permissions_observed: true, failed: false })])
    }
    fn item(session: &str) -> J {
        super::super::ojson::obj(vec![("id", J::s("x")), ("sessionID", J::s(session))])
    }

    #[test]
    fn state_priority_follows_the_reference() {
        let m = mission(&["root"]);
        let actor = &m.actors[0];
        let read = ActorRead {
            owned: true,
            session: Some(session("root", None)),
            inbox: Some(1),
            tree: Some(tree(&[session("root", None), session("kid", Some("root"))])),
            ..Default::default()
        };
        let none = HashSet::new();
        let reports = HashSet::from([("m".to_owned(), "root".to_owned())]);
        let idle = |_: &str| false;
        let kid = |id: &str| id == "kid";
        let me = |id: &str| id == "root";
        let all = resources(vec![item("kid")], vec![item("root")], vec![]);
        assert_eq!(state(&m, actor, Some(&read), &all, true, &me, &reports, &none), "permission");
        let forms = resources(vec![item("other")], vec![item("global")], vec![]);
        assert_eq!(state(&m, actor, Some(&read), &forms, true, &me, &reports, &none), "form");
        let empty = resources(vec![], vec![], vec![]);
        assert_eq!(state(&m, actor, Some(&read), &empty, true, &me, &reports, &none), "running");
        assert_eq!(state(&m, actor, Some(&read), &empty, true, &kid, &reports, &none), "background");
        assert_eq!(state(&m, actor, Some(&read), &empty, true, &idle, &reports, &none), "queued");
        let quiet = ActorRead { inbox: Some(0), ..read };
        assert_eq!(state(&m, actor, Some(&quiet), &empty, true, &idle, &reports, &none), "idle-without-report");
        assert_eq!(state(&m, actor, Some(&quiet), &empty, true, &idle, &none, &none), "unknown");
        assert_eq!(state(&m, actor, Some(&quiet), &empty, false, &idle, &reports, &none), "unknown");
        let shell = resources(vec![], vec![], vec![super::super::ojson::obj(vec![("status", J::s("running"))])]);
        assert_eq!(state(&m, actor, Some(&quiet), &shell, true, &idle, &reports, &none), "unknown");
        let gone = ActorRead { missing: true, ..Default::default() };
        assert_eq!(state(&m, actor, Some(&gone), &empty, true, &idle, &reports, &none), "missing");
        // An oversized family still shows its own request or run.
        let big = ActorRead { session: Some(session("root", None)), failed: true, family_failed: true, ..Default::default() };
        assert_eq!(state(&m, actor, Some(&big), &forms, true, &me, &reports, &none), "form");
        assert_eq!(state(&m, actor, Some(&big), &empty, true, &me, &reports, &none), "running");
        assert_eq!(state(&m, actor, Some(&big), &empty, true, &idle, &reports, &none), "unknown");
    }

    struct FakeActivityNative {
        sessions: HashMap<String, Option<String>>,
        active: Vec<String>,
        permissions: Vec<String>,
        forms: Vec<String>,
        get_calls: usize,
        list_calls: usize,
    }

    async fn spawn_activity_fixture(
        dir: String,
        state: std::sync::Arc<std::sync::Mutex<FakeActivityNative>>,
    ) -> std::net::SocketAddr {
        use axum::{
            Json, Router,
            extract::{Path, Query, State},
            http::StatusCode,
            routing::get,
        };
        use serde_json::{Value, json};
        let app = Router::new()
            .route(
                "/api/session/{id}",
                get({
                    let d = dir.clone();
                    move |State(st): State<std::sync::Arc<std::sync::Mutex<FakeActivityNative>>>, Path(id): Path<String>| {
                        let d = d.clone();
                        async move {
                            let mut g = st.lock().unwrap();
                            g.get_calls += 1;
                            match g.sessions.get(&id).cloned() {
                                Some(parent) => Ok(Json(json!({
                                    "data": {
                                        "id": id,
                                        "projectID": "p",
                                        "parentID": parent,
                                        "location": { "directory": d }
                                    }
                                }))),
                                None => Err(StatusCode::NOT_FOUND),
                            }
                        }
                    }
                }),
            )
            .route(
                "/api/session",
                get({
                    let d = dir.clone();
                    move |State(st): State<std::sync::Arc<std::sync::Mutex<FakeActivityNative>>>,
                          Query(q): Query<HashMap<String, String>>| {
                        let d = d.clone();
                        async move {
                            let mut g = st.lock().unwrap();
                            g.list_calls += 1;
                            let parent = q.get("parentID").cloned();
                            let rows: Vec<Value> = g
                                .sessions
                                .iter()
                                .filter(|(_, p)| *p == &parent)
                                .map(|(id, p)| {
                                    json!({
                                        "id": id,
                                        "projectID": "p",
                                        "parentID": p,
                                        "location": { "directory": d }
                                    })
                                })
                                .collect();
                            Json(json!({ "data": rows, "cursor": { "next": Value::Null } }))
                        }
                    }
                }),
            )
            .route(
                "/api/session/active",
                get(|State(st): State<std::sync::Arc<std::sync::Mutex<FakeActivityNative>>>| async move {
                    let g = st.lock().unwrap();
                    let mut map = serde_json::Map::new();
                    for id in &g.active {
                        map.insert(id.clone(), json!({ "type": "running" }));
                    }
                    Json(json!({ "data": Value::Object(map) }))
                }),
            )
            .route(
                "/api/shell",
                get({
                    let d = dir.clone();
                    move || {
                        let d = d.clone();
                        async move { Json(json!({ "data": [], "location": { "directory": d } })) }
                    }
                }),
            )
            .route(
                "/api/form",
                get({
                    let d = dir.clone();
                    move |State(st): State<std::sync::Arc<std::sync::Mutex<FakeActivityNative>>>| {
                        let d = d.clone();
                        async move {
                            let g = st.lock().unwrap();
                            let rows: Vec<Value> =
                                g.forms.iter().map(|s| json!({ "id": format!("f_{s}"), "sessionID": s })).collect();
                            Json(json!({ "data": rows, "location": { "directory": d } }))
                        }
                    }
                }),
            )
            .route(
                "/api/permission/request",
                get({
                    let d = dir.clone();
                    move |State(st): State<std::sync::Arc<std::sync::Mutex<FakeActivityNative>>>| {
                        let d = d.clone();
                        async move {
                            let g = st.lock().unwrap();
                            let rows: Vec<Value> = g
                                .permissions
                                .iter()
                                .map(|s| json!({ "id": format!("p_{s}"), "sessionID": s }))
                                .collect();
                            Json(json!({ "data": rows, "location": { "directory": d } }))
                        }
                    }
                }),
            )
            .with_state(state);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        addr
    }

    fn test_app_and_workspace(
        dir: &std::path::Path,
        dir_str: &str,
        addr: std::net::SocketAddr,
    ) -> (std::sync::Arc<crate::App>, crate::Workspace) {
        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "opencode".into(),
            password: None,
            file: None,
            cookie: "cn".into(),
            token: false,
            skip: true,
            managed_local: false,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.join("config.yaml").to_str().unwrap(),
        ));
        let app = crate::App::new(
            auth,
            0,
            dir.to_path_buf(),
            dir.to_path_buf(),
            false,
            settings,
            serde_json::Value::Null,
            crate::opencode::Native::test_connection(addr),
            std::path::PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
            None,
        );
        let wid = uuid::Uuid::new_v4();
        let ws = crate::Workspace {
            id: wid,
            request_id: None,
            path: dir.to_path_buf(),
            name: None,
            status: "ready",
            proxy_path: format!("/workspaces/{wid}/instance"),
            binary_id: std::path::PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: serde_json::json!({ "directory": dir_str }),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws.clone());
        (std::sync::Arc::new(app), ws)
    }

    fn mission_at(dir: &str, status: &str, actor_id: &str) -> Mission {
        Mission {
            id: format!("m_{status}_{actor_id}"),
            project: "p".into(),
            status: status.into(),
            run_state: None,
            control_unavailable: false,
            pausing_control: false,
            actors: vec![Actor {
                session: actor_id.into(),
                location: Loc { directory: dir.into(), workspace: None },
            }],
            report_owed: HashSet::new(),
            call_open: HashSet::new(),
            task_contexts: HashMap::new(),
        }
    }

    #[tokio::test]
    async fn completed_mission_skips_family_walk_and_session_updated_keeps_cached_trees() {
        let dir = dunce::canonicalize(crate::shared::test_dir("missions-act-1753")).unwrap();
        let dir_str = dir.to_string_lossy().into_owned();
        let st = std::sync::Arc::new(std::sync::Mutex::new(FakeActivityNative {
            sessions: HashMap::from([
                ("coord".into(), None),
                ("child".into(), Some("coord".into())),
                ("live".into(), None),
            ]),
            active: vec!["child".into()],
            permissions: vec![],
            forms: vec![],
            get_calls: 0,
            list_calls: 0,
        }));
        let addr = spawn_activity_fixture(dir_str.clone(), st.clone()).await;
        let (app, ws) = test_app_and_workspace(&dir, &dir_str, addr);
        let ep = app.native.endpoint().unwrap();
        let cache = super::super::cache::ActivityCache::new();
        let current = || true;

        let done = vec![mission_at(&dir_str, "completed", "coord")];
        let obs = Observer::new(&app, &ws, ep.clone(), &cache, Instant::now() + Duration::from_secs(15), &current);
        let result = project(&obs, "p", &done).await;
        assert_eq!(st.lock().unwrap().list_calls, 0, "completed mission skips session.list family walk");
        assert_eq!(result.missions[0].actors[0].1, "background", "active descendant still observed");

        let active = vec![mission_at(&dir_str, "active", "live")];
        let obs = Observer::new(&app, &ws, ep.clone(), &cache, Instant::now() + Duration::from_secs(15), &current);
        project(&obs, "p", &active).await;
        let after_warm = st.lock().unwrap().list_calls;
        assert!(after_warm > 0, "active mission walks family");

        cache.observe_event(&ep, "session.updated");
        let obs = Observer::new(&app, &ws, ep.clone(), &cache, Instant::now() + Duration::from_secs(15), &current);
        project(&obs, "p", &active).await;
        assert_eq!(st.lock().unwrap().list_calls, after_warm, "session.updated does not flush cached trees");

        cache.observe_event(&ep, "session.created");
        let obs = Observer::new(&app, &ws, ep.clone(), &cache, Instant::now() + Duration::from_secs(15), &current);
        project(&obs, "p", &active).await;
        assert!(st.lock().unwrap().list_calls > after_warm, "structural event invalidates cached trees");
    }

    #[tokio::test]
    async fn completed_mission_walks_family_when_descendant_asks_and_caches_request_ancestry() {
        let dir = dunce::canonicalize(crate::shared::test_dir("missions-act-1779-1782")).unwrap();
        let dir_str = dir.to_string_lossy().into_owned();
        let base_sessions = HashMap::from([
            ("coord".into(), None),
            ("child".into(), Some("coord".into())),
            ("grandchild".into(), Some("child".into())),
            ("stranger".into(), None),
        ]);
        let run = |permissions: Vec<&str>, forms: Vec<&str>| {
            let dir = dir.clone();
            let dir_str = dir_str.clone();
            let sessions = base_sessions.clone();
            let permissions: Vec<String> = permissions.into_iter().map(str::to_owned).collect();
            let forms: Vec<String> = forms.into_iter().map(str::to_owned).collect();
            async move {
                let st = std::sync::Arc::new(std::sync::Mutex::new(FakeActivityNative {
                    sessions,
                    active: vec![],
                    permissions,
                    forms,
                    get_calls: 0,
                    list_calls: 0,
                }));
                let addr = spawn_activity_fixture(dir_str.clone(), st.clone()).await;
                let (app, ws) = test_app_and_workspace(&dir, &dir_str, addr);
                let ep = app.native.endpoint().unwrap();
                let cache = super::super::cache::ActivityCache::new();
                let current = || true;
                let done = vec![mission_at(&dir_str, "completed", "coord")];
                let obs =
                    Observer::new(&app, &ws, ep, &cache, Instant::now() + Duration::from_secs(15), &current);
                let res = project(&obs, "p", &done).await;
                let list_calls = st.lock().unwrap().list_calls;
                (res, list_calls)
            }
        };

        let (asked, _) = run(vec!["grandchild"], vec![]).await;
        assert_eq!(asked.missions[0].actors[0].1, "permission");
        assert_eq!(asked.missions[0].family.state, "observed");
        let mut members: Vec<&str> = asked.missions[0].family.members.iter().map(|m| m.session.as_str()).collect();
        members.sort();
        assert_eq!(members, vec!["child", "coord", "grandchild"]);

        let (form, _) = run(vec![], vec!["child"]).await;
        assert_eq!(form.missions[0].actors[0].1, "form");

        let (stranger_res, stranger_lists) = run(vec!["stranger"], vec![]).await;
        assert_eq!(stranger_lists, 0, "unrelated request leaves completed family unwalked");
        assert_eq!(stranger_res.missions[0].actors[0].1, "unknown");

        let (own_res, own_lists) = run(vec!["coord"], vec![]).await;
        assert_eq!(own_lists, 0, "actor own request leaves completed family unwalked");
        assert_eq!(own_res.missions[0].actors[0].1, "permission");

        // #1782: A pending request's ancestry is read once across observations, not at each of them.
        let st = std::sync::Arc::new(std::sync::Mutex::new(FakeActivityNative {
            sessions: base_sessions,
            active: vec![],
            permissions: vec!["stranger".into()],
            forms: vec![],
            get_calls: 0,
            list_calls: 0,
        }));
        let addr = spawn_activity_fixture(dir_str.clone(), st.clone()).await;
        let (app, ws) = test_app_and_workspace(&dir, &dir_str, addr);
        let ep = app.native.endpoint().unwrap();
        let cache = super::super::cache::ActivityCache::new();
        let current = || true;
        let done = vec![mission_at(&dir_str, "completed", "coord")];

        let obs = Observer::new(&app, &ws, ep.clone(), &cache, Instant::now() + Duration::from_secs(15), &current);
        project(&obs, "p", &done).await;
        let first_gets = st.lock().unwrap().get_calls;
        assert_eq!(first_gets, 2, "first read gets coord + stranger");

        let obs = Observer::new(&app, &ws, ep.clone(), &cache, Instant::now() + Duration::from_secs(15), &current);
        project(&obs, "p", &done).await;
        assert_eq!(
            st.lock().unwrap().get_calls,
            first_gets + 1,
            "second read only re-reads actor, reusing cached stranger parent"
        );
    }
}
