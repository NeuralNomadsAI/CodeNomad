use crate::{
    backend::Backend,
    catalog::{InventoryScope, Member, Project, Sessions},
    history::Result,
    platform::reads::Reads,
};
use codenomad_client::{Receiver, git::Repository};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    sync::atomic::{AtomicU64, Ordering},
};

pub(super) type InventorySnapshot = (
    Sessions,
    Vec<(String, u64)>,
    Vec<codenomad_client::http::ChildSession>,
);

pub(super) async fn load(
    backend: &Backend,
    project: &Project,
    selected: Option<&str>,
    reads: &Reads,
    cancelled: &Receiver<()>,
    presence_epoch: &AtomicU64,
) -> Result<Option<InventorySnapshot>> {
    let native = {
        let _permit = reads
            .background(cancelled)
            .await
            .ok_or("catalogue closed")?;
        backend.native_project(project).await?
    };
    let Some(native) = native else {
        return Ok(None);
    };
    let trees = {
        let _permit = reads
            .background(cancelled)
            .await
            .ok_or("catalogue closed")?;
        let mut workspace = backend.clone();
        workspace.workspace.clone_from(&project.id);
        workspace.git_worktrees(false).await?
    };
    if trees.repository == Repository::Unknown {
        return Err("worktree ownership unavailable".into());
    }
    // A folder without Git has no worktrees: the opened folder alone serves its sessions.
    let git = trees.repository == Repository::Git;
    let trees = if git { trees.trees } else { Vec::new() };
    let directory = if git {
        let root = trees
            .iter()
            .find(|tree| tree.slug == "root")
            .ok_or("worktree root missing")?;
        root.service_directory.as_deref().unwrap_or(&project.path)
    } else {
        &project.path
    };
    let mut members = Vec::<Member>::new();
    let mut ids = HashSet::new();
    let mut id_epochs = HashMap::<String, u64>::new();
    let mut bytes = 0;
    let mut scopes = VecDeque::from([InventoryScope::NativeProject(&native)]);
    if native != "global" {
        scopes.push_back(InventoryScope::GlobalDirectory(directory));
    }
    while let Some(initial_scope) = scopes.pop_front() {
        let is_global_directory = matches!(initial_scope, InventoryScope::GlobalDirectory(_));
        let mut scope = initial_scope;
        let mut consumed = HashSet::new();
        let mut cursor;
        loop {
            let (next, read_epoch) = {
                let _permit = reads
                    .background(cancelled)
                    .await
                    .ok_or("catalogue closed")?;
                let epoch = presence_epoch
                    .fetch_add(1, Ordering::SeqCst)
                    .wrapping_add(1);
                match backend.session_inventory(project, scope).await {
                    Ok(page) => (page, epoch),
                    Err(_) if is_global_directory && consumed.is_empty() => {
                        scopes.push_back(InventoryScope::Directory(directory));
                        break;
                    }
                    Err(err) => return Err(err),
                }
            };
            for member in next.members {
                id_epochs
                    .entry(member.session.id.clone())
                    .and_modify(|e| *e = (*e).max(read_epoch))
                    .or_insert(read_epoch);
                if ids.insert(member.session.id.clone()) {
                    bytes += member.session.id.len()
                        + member.session.title.len()
                        + member.directory.len()
                        + member.parent.as_ref().map_or(0, String::len);
                    if bytes > 24 * 1024 * 1024 {
                        return Err("catalogue text budget reached".into());
                    }
                    members.push(member);
                }
            }
            let Some(next) = next.next else { break };
            let mut hash = DefaultHasher::new();
            next.hash(&mut hash);
            if consumed.len() >= 999 || !consumed.insert(hash.finish()) {
                return Err("session pagination exceeded its bound".into());
            }
            cursor = next;
            scope = InventoryScope::Continue(&cursor);
        }
    }
    let (rows, children) = super::families::project(members, &project.path, &trees, selected);
    let proofs: Vec<(String, u64)> = rows
        .iter()
        .filter_map(|row| Some((row.id.clone(), *id_epochs.get(&row.id)?)))
        .collect();
    Ok(Some((Sessions { rows, next: None }, proofs, children)))
}
