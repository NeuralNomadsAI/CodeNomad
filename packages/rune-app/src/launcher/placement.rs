use super::{Backend, Project, Reply, State};
use crate::{
    catalog::{InventoryScope, Member},
    git,
    history::Result,
    workspace,
};
use std::collections::{HashMap, HashSet};

const ERROR: &str = "sessionList.worktreeMove.error";

pub(crate) use crate::git::{
    PlacementServer, can_reconcile_placement as can_reconcile, placement_server as server,
};

pub(crate) enum Placement {
    Verified {
        bound: Backend,
        title: String,
        actual: String,
        confirmed: bool,
        attempted: bool,
    },
    Held(PlacementServer, git::PlacementHold),
}

impl Placement {
    pub(crate) fn apply_created(self, s: &mut State, tx: &mut rune::Tx) -> bool {
        match self {
            Self::Held(origin, hold) => {
                s.git.hold_placement_for(origin, hold);
                false
            }
            Self::Verified {
                bound,
                title,
                actual,
                confirmed,
                ..
            } => {
                if workspace::active_session(s) == Some(bound.session.as_str())
                    && git::placement(s) != Some(actual.as_str())
                {
                    super::sessions::bind(s, bound, title, None, &actual, tx);
                }
                confirmed
            }
        }
    }
}

impl super::Launcher {
    pub(crate) fn start_place(&mut self, id: String, current: String, target: String) {
        let (Some(backend), Some(project)) = (self.connection.clone(), self.project.clone()) else {
            return;
        };
        let origin = server(&backend);
        self.job(ERROR, async move {
            let placement =
                move_family(origin, &backend, &project, &id, &current, &target, |_| {}).await?;
            Ok(match placement {
                Placement::Verified {
                    bound,
                    title,
                    actual,
                    confirmed,
                    attempted,
                } => Reply::Placed(bound, title, actual, confirmed, attempted),
                Placement::Held(origin, hold) => Reply::PlacementUnconfirmed(origin, hold),
            })
        });
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn place(s: &mut State, target: String) {
    if !git::can_place(s) || !git::placeable(s, &target) {
        return;
    }
    let Some(id) = workspace::active_session(s).map(str::to_owned) else {
        return;
    };
    let Some(current) = git::placement(s).map(str::to_owned) else {
        return;
    };
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    l.start_place(id, current, target);
}

pub(crate) async fn move_family(
    origin: PlacementServer,
    backend: &Backend,
    project: &Project,
    id: &str,
    current: &str,
    target: &str,
    protect: impl Fn(&HashSet<String>),
) -> Result<Placement> {
    let (bound, info, actual) = backend.bind_session_placed(project, id, false).await?;
    let native = backend
        .native_project(project)
        .await?
        .ok_or("missing project inventory")?;
    let before = inventory(backend, project, &native).await?;
    let family = family(&before, id)?;
    let trees = bound.git_worktrees(false).await?;
    let tree = trees
        .trees
        .iter()
        .find(|tree| tree.slug == target && !tree.missing)
        .ok_or("checkout is no longer available")?;
    let all_there = |rows: &[&Member]| {
        rows.iter().all(|m| {
            codenomad_client::same_server_path(&m.directory, &tree.directory)
                || tree
                    .service_directory
                    .as_ref()
                    .is_some_and(|d| codenomad_client::same_server_path(&m.directory, d))
        })
    };
    let already_placed = actual == target && all_there(&family);
    if already_placed || actual != current && actual != target {
        return Ok(Placement::Verified {
            bound,
            title: info.title,
            actual,
            confirmed: already_placed,
            attempted: false,
        });
    }

    let mut affected: HashSet<_> = family
        .iter()
        .map(|member| member.session.id.clone())
        .collect();
    protect(&affected);
    let moved = bound.place_session(target).await;
    if let Ok(members) = &moved {
        affected.extend(members.iter().cloned());
        protect(&affected);
    }
    // A transport failure cannot establish when the server finished the POST.
    let answered = moved.as_ref().err().is_none_or(|error| {
        error
            .downcast_ref::<codenomad_client::git::Refusal>()
            .is_some_and(codenomad_client::git::Refusal::placement_answered)
    });
    // The move ends the conversation's event stream. If no other one vouched for the server meanwhile,
    // the server says again who it is, then the reads are done again.
    for _ in 0..if answered { 2 } else { 0 } {
        if !can_reconcile(backend) && backend.attest_server().await.is_err() {
            continue;
        }
        let Ok((bound, title, actual)) =
            reconcile(backend, project, id, &native, &mut affected, &protect).await
        else {
            break;
        };
        if can_reconcile(&bound) {
            return Ok(Placement::Verified {
                bound,
                title,
                confirmed: moved.is_ok() && actual == target,
                actual,
                attempted: true,
            });
        }
    }
    Ok(Placement::Held(
        origin,
        git::PlacementHold { members: affected },
    ))
}

async fn inventory(backend: &Backend, project: &Project, native: &str) -> Result<Vec<Member>> {
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let mut cursors = HashSet::new();
    let mut cursor: Option<String> = None;
    let mut bytes = 0;
    loop {
        let scope = cursor.as_deref().map_or(
            InventoryScope::NativeProject(native),
            InventoryScope::Continue,
        );
        let page = backend.session_inventory(project, scope).await?;
        for row in page.members {
            bytes += row.session.title.len()
                + row.session.id.len()
                + row.directory.len()
                + row.parent.as_ref().map_or(0, String::len);
            if bytes > 24 * 1024 * 1024 || !seen.insert(row.session.id.clone()) {
                return Err("incomplete project inventory".into());
            }
            rows.push(row);
        }
        let Some(next) = page.next else {
            return Ok(rows);
        };
        if cursors.len() >= 999 || !cursors.insert(next.clone()) {
            return Err("project inventory did not complete".into());
        }
        cursor = Some(next);
    }
}

fn family<'a>(rows: &'a [Member], session: &str) -> Result<Vec<&'a Member>> {
    let by_id: HashMap<_, _> = rows.iter().map(|m| (m.session.id.as_str(), m)).collect();
    let root = |id: &str| {
        let mut id = *by_id.get_key_value(id)?.0;
        for _ in 0..64 {
            match by_id.get(id)?.parent.as_deref() {
                Some(parent) => id = parent,
                None => return Some(id),
            }
        }
        None
    };
    let owner = root(session).ok_or("missing conversation family")?;
    Ok(rows
        .iter()
        .filter(|m| root(&m.session.id) == Some(owner))
        .collect())
}

async fn reconcile(
    backend: &Backend,
    project: &Project,
    selected: &str,
    native: &str,
    affected: &mut HashSet<String>,
    protect: impl FnOnce(&HashSet<String>),
) -> Result<(Backend, String, String)> {
    let rows = inventory(backend, project, native).await?;
    let previous = affected.len();
    affected.extend(
        family(&rows, selected)?
            .into_iter()
            .map(|m| m.session.id.clone()),
    );
    if affected.len() > previous {
        protect(affected);
    }
    let (bound, info, actual) = backend
        .bind_session_placed(project, selected, false)
        .await?;
    let directories: HashSet<_> = rows
        .iter()
        .filter(|m| affected.contains(&m.session.id))
        .map(|m| m.directory.as_str())
        .collect();
    for directory in directories {
        if !bound.placement_activity(directory).await?["data"].is_object() {
            return Err("activity unavailable".into());
        }
    }
    Ok((bound, info.title, actual))
}

/// Reads where the family is and releases it, even when the move's reply was lost: the server
/// refuses requests for these conversations while it is still moving them.
pub(crate) fn retry(s: &mut State) {
    let Some(id) = workspace::active_session(s).map(str::to_owned) else {
        return;
    };
    let Some(hold) = git::placement_hold(s) else {
        return;
    };
    let Some(l) = s.screen.launcher_mut().filter(|l| !l.pending) else {
        return;
    };
    let (Some(backend), Some(project)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    if !can_reconcile(&backend) {
        return;
    }
    let origin = server(&backend);
    l.job(ERROR, async move {
        let native = backend
            .native_project(&project)
            .await?
            .ok_or("missing project inventory")?;
        let mut affected = hold.members.clone();
        match reconcile(&backend, &project, &id, &native, &mut affected, |_| {}).await {
            Ok((bound, title, actual)) => {
                Ok(Reply::PlacementReconciled(bound, title, actual, hold))
            }
            Err(_) if affected.len() > hold.members.len() => Ok(Reply::PlacementUnconfirmed(
                origin,
                git::PlacementHold { members: affected },
            )),
            Err(error) => Err(error),
        }
    });
}
