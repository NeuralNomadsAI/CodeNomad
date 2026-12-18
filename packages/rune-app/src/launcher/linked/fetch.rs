use super::{LinkedReply, Location, Pages};
use crate::{
    State,
    platform::{self, reads},
};
use codenomad_client::bounded;
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
};

fn cursor_hash(cursor: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    cursor.hash(&mut hash);
    hash.finish()
}

pub(in crate::launcher) fn load(s: &mut State) {
    #[cfg(target_arch = "wasm32")]
    if crate::platform::pairing::required(s) {
        return;
    }
    let reads = s.reads.clone();
    let Some(l) = s.screen.launcher_mut() else {
        return;
    };
    if l.authentication_required {
        return;
    }
    let (Some(backend), Some(project)) = (l.connection.clone(), l.project.clone()) else {
        return;
    };
    let project_id = project.id.clone();
    let connection_generation = l.connection_generation;
    let force = std::mem::take(&mut l.linked.force_reload);
    let target = l.creation_uncertain_linked.clone();
    let resume = (!force && target.is_none())
        .then(|| {
            l.linked
                .pages
                .as_ref()
                .filter(|pages| l.linked.failed && !pages.remaining.is_empty())
                .cloned()
        })
        .flatten();
    let wake = l.wake.clone();
    let (cancel, cancelled) = bounded(1);
    let (out, input) = bounded(1);
    l.linked.job = Some((project_id, connection_generation, cancel, input));
    l.linked.failed = false;
    platform::spawn(async move {
        let read = async {
            let mut pages = match resume {
                Some(pages) => pages,
                None => {
                    let Some(_slot) = reads.background(&cancelled).await else {
                        return;
                    };
                    let dirs = match backend.linked_session_directories(&project).await {
                        Ok(dirs) => dirs,
                        Err(err) => {
                            drop(_slot);
                            let _ = out.send(Err(err)).await;
                            wake();
                            return;
                        }
                    };
                    drop(_slot);
                    let mut remaining: VecDeque<Location> = dirs
                        .into_iter()
                        .map(|directory| Location {
                            directory,
                            ..Default::default()
                        })
                        .collect();
                    if let Some(target_dir) = target.as_deref() {
                        if let Some(pos) = remaining.iter().position(|loc| {
                            codenomad_client::same_server_path(&loc.directory, target_dir)
                        }) {
                            if pos > 0
                                && let Some(priority) = remaining.remove(pos)
                            {
                                remaining.push_front(priority);
                            }
                        } else {
                            remaining.push_front(Location {
                                directory: target_dir.to_owned(),
                                synthetic_target: true,
                                ..Default::default()
                            });
                        }
                    }
                    Pages {
                        rows: Vec::new(),
                        remaining,
                    }
                }
            };
            let mut ids = pages.rows.iter().map(|row| row.id.clone()).collect();
            let mut target_verified = false;
            let mut deferred_target: Option<Location> = None;
            let mut unauthorized = false;
            for _ in 0..1000 {
                let Some(mut location) = pages.remaining.pop_front() else {
                    break;
                };
                let matches_target = target.as_deref().is_some_and(|target_dir| {
                    codenomad_client::same_server_path(&location.directory, target_dir)
                });
                let Some(_slot) = reads.background(&cancelled).await else {
                    return;
                };
                let page_res = backend
                    .linked_session_page(&project, &location.directory, location.cursor.as_deref())
                    .await;
                drop(_slot);
                let page = match page_res {
                    Ok(page) => page,
                    Err(err) => {
                        if codenomad_client::session_actions::is_unauthorized(err.as_ref()) {
                            pages.remaining.push_front(location);
                            unauthorized = true;
                            break;
                        }
                        if location.synthetic_target {
                            if err.is::<codenomad_client::catalog::LocationUnavailable>() {
                                let mut workspace = backend.clone();
                                workspace.workspace.clone_from(&project.id);
                                let Some(_slot) = reads.background(&cancelled).await else {
                                    return;
                                };
                                let wt_res = workspace.git_worktrees(true).await;
                                drop(_slot);
                                if let Err(wt_err) = &wt_res
                                    && (codenomad_client::session_actions::is_unauthorized(
                                        wt_err.as_ref(),
                                    ) || wt_err
                                        .downcast_ref::<codenomad_client::git::Refusal>()
                                        .is_some_and(|r| r.status == 401))
                                {
                                    pages.remaining.push_front(location);
                                    unauthorized = true;
                                    break;
                                }
                                let target_absent = wt_res.ok().is_some_and(|trees| {
                                    matches!(
                                        trees.repository,
                                        codenomad_client::git::Repository::Git
                                            | codenomad_client::git::Repository::Uninitialized
                                    ) && !trees.trees.iter().any(|tree| {
                                        !tree.missing
                                            && (codenomad_client::same_server_path(
                                                &tree.directory,
                                                &location.directory,
                                            ) || tree.service_directory.as_deref().is_some_and(
                                                |service| {
                                                    codenomad_client::same_server_path(
                                                        service,
                                                        &location.directory,
                                                    )
                                                },
                                            ))
                                    })
                                });
                                if target_absent {
                                    let Some(_slot) = reads.background(&cancelled).await else {
                                        return;
                                    };
                                    let retry_res = backend
                                        .linked_session_page(
                                            &project,
                                            &location.directory,
                                            location.cursor.as_deref(),
                                        )
                                        .await;
                                    drop(_slot);
                                    match retry_res {
                                        Ok(page) => page,
                                        Err(retry_err)
                                            if codenomad_client::session_actions::is_unauthorized(
                                                retry_err.as_ref(),
                                            ) =>
                                        {
                                            pages.remaining.push_front(location);
                                            unauthorized = true;
                                            break;
                                        }
                                        Err(retry_err)
                                            if retry_err.is::<codenomad_client::catalog::LocationUnavailable>() =>
                                        {
                                            target_verified = true;
                                            continue;
                                        }
                                        Err(_) => {
                                            deferred_target = Some(location);
                                            continue;
                                        }
                                    }
                                } else {
                                    deferred_target = Some(location);
                                    continue;
                                }
                            } else {
                                deferred_target = Some(location);
                                continue;
                            }
                        } else {
                            pages.remaining.push_front(location);
                            break;
                        }
                    }
                };
                let kept_all = pages.keep(page.rows, &mut ids);
                if matches_target && (kept_all && page.next.is_none() || !kept_all) {
                    target_verified = true;
                }
                if !kept_all {
                    pages.remaining.push_front(location);
                    break;
                }
                if let Some(next) = page.next {
                    if location.seen.len() >= 1000 || !location.seen.insert(cursor_hash(&next)) {
                        pages.remaining.push_front(location);
                        break;
                    }
                    location.cursor = Some(next);
                    if matches_target {
                        pages.remaining.push_front(location);
                    } else {
                        pages.remaining.push_back(location);
                    }
                }
            }
            if let Some(location) = deferred_target {
                pages.remaining.push_front(location);
            }
            let complete = pages.remaining.is_empty();
            if target.is_none() {
                target_verified = complete;
            }
            let _ = out
                .send(Ok(LinkedReply {
                    pages,
                    complete,
                    target_verified,
                    unauthorized,
                }))
                .await;
            wake();
        };
        reads::cancellable(&cancelled, read).await;
    });
}
