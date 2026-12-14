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
    HashSet<(bool, String)>,
);

pub(super) async fn load(
    backend: &Backend,
    project: &Project,
    selected: Option<&str>,
    reads: &Reads,
    cancelled: &Receiver<()>,
    presence_epoch: &AtomicU64,
) -> Result<Option<InventorySnapshot>> {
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
    let git = trees.repository == Repository::Git;
    let native = if git {
        let _permit = reads
            .background(cancelled)
            .await
            .ok_or("catalogue closed")?;
        let Some(native) = backend.native_project(project).await? else {
            return Ok(None);
        };
        Some(native)
    } else {
        None
    };
    let root = trees
        .trees
        .iter()
        .find(|tree| tree.slug == "root")
        .ok_or("worktree root missing")?;
    let directory = root.service_directory.as_deref().unwrap_or(&project.path);
    let mut scopes = VecDeque::new();
    match &native {
        Some(native) => {
            scopes.push_back(InventoryScope::NativeProject(native));
            if native != "global" {
                scopes.push_back(InventoryScope::GlobalDirectory(directory));
            }
        }
        // A folder without Git has no project-wide scan: its own directory, child sessions
        // included, is the whole inventory.
        None => scopes.push_back(InventoryScope::Directory(directory)),
    }
    let mut members = Vec::<Member>::new();
    let mut ids = HashSet::new();
    let mut id_epochs = HashMap::<String, u64>::new();
    let mut bytes = 0;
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
    let owned_dirs = super::families::owned_directory_keys(&project.path, &trees.trees);
    let (rows, children) = super::families::project(members, &project.path, &trees.trees, selected);
    let proofs: Vec<(String, u64)> = rows
        .iter()
        .filter_map(|row| Some((row.id.clone(), *id_epochs.get(&row.id)?)))
        .collect();
    Ok(Some((
        Sessions { rows, next: None },
        proofs,
        children,
        owned_dirs,
    )))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_folder_without_git_inventories_its_own_directory_with_subagent_sessions() {
        crate::platform::block_on(async {
            let http = std::sync::Arc::new(crate::files::test_http::Http::new().await);
            let backend = http.backend.clone();
            let project = Project {
                id: "owned".into(),
                path: "/plain".into(),
                temporary: false,
            };
            let (reads, epoch) = (Reads::default(), AtomicU64::new(0));
            let (_alive, cancelled) = codenomad_client::bounded(1);
            let session = |id: &str, parent: Option<&str>| {
                json!({"id":id,"title":id,"parentID":parent,"location":{"directory":"/plain"},
                    "time":{"created":1,"updated":2}})
            };
            // A failed check drops the connection, and the read below fails with it.
            crate::platform::spawn(async move {
                let request = http.accept().await;
                assert!(request.header.contains("/worktrees"), "{}", request.header);
                request
                    .reply(
                        200,
                        json!({"gitAvailable":true,"isGitRepo":false,"worktrees":[{"slug":"root","directory":"/plain"}]}),
                    )
                    .await;
                let request = http.accept().await;
                let line = request.header.lines().next().unwrap().to_owned();
                assert!(line.contains("/instance/api/session?"), "{line}");
                assert!(line.contains("directory=%2Fplain"), "{line}");
                assert!(
                    !line.contains("project=") && !line.contains("parentID"),
                    "{line}"
                );
                let rows = [
                    session("ses-root", None),
                    session("ses-sub", Some("ses-root")),
                ];
                request.reply(200, json!({"data":rows,"cursor":null})).await;
            });
            let (sessions, _, children, _) =
                load(&backend, &project, None, &reads, &cancelled, &epoch)
                    .await
                    .unwrap()
                    .expect("inventory without Git");
            let ids = |ids: Vec<&str>| ids.join(",");
            assert_eq!(
                ids(sessions.rows.iter().map(|r| r.id.as_str()).collect()),
                "ses-root"
            );
            assert_eq!(
                ids(children.iter().map(|c| c.id.as_str()).collect()),
                "ses-sub"
            );
        });
    }
}
