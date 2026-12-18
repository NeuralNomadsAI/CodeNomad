use std::path::Path;

use notify::EventKind;

use crate::shared::panic_guard::Lock;

use super::state::{Subscriber, SubscriptionMap, WatchKey};

fn is_git_or_admin_entry(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
        #[cfg(windows)]
        {
            [".git", "gitdir", "commondir", "HEAD", "config", "config.worktree", "objects", "refs"]
                .iter()
                .any(|marker| name.eq_ignore_ascii_case(marker))
        }
        #[cfg(not(windows))]
        {
            matches!(name, ".git" | "gitdir" | "commondir" | "HEAD" | "config" | "config.worktree" | "objects" | "refs")
        }
    })
}

fn is_worktrees_dir(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|name| {
        #[cfg(windows)]
        {
            name.eq_ignore_ascii_case("worktrees")
        }
        #[cfg(not(windows))]
        {
            name == "worktrees"
        }
    })
}

fn collect_ids(map: &SubscriptionMap, ids: &[u64], out: &mut Vec<Subscriber>) {
    for id in ids {
        if let Some(sub) = map.all.get(id) {
            out.push(sub.clone());
        }
    }
}

pub(super) fn dispatch_event(
    subscriptions: &Lock<SubscriptionMap>,
    watcher_epoch: u64,
    res: notify::Result<notify::Event>,
) {
    let to_trip: Vec<Subscriber> = match res {
        Err(_) => {
            let mut map = subscriptions.lock().unwrap();
            if watcher_epoch == map.error_epoch {
                map.errored = true;
            }
            map.all.values().cloned().collect()
        }
        Ok(event) => {
            if event.need_rescan() || matches!(event.kind, EventKind::Any | EventKind::Other) || event.paths.is_empty()
            {
                let mut map = subscriptions.lock().unwrap();
                let keys: Vec<WatchKey> = map.watched_paths.iter().cloned().collect();
                map.stale_paths.extend(keys);
                map.all.values().cloned().collect()
            } else if matches!(event.kind, EventKind::Access(_)) {
                return;
            } else {
                let structural =
                    matches!(event.kind, EventKind::Remove(_) | EventKind::Modify(notify::event::ModifyKind::Name(_)));
                // Pure folder creation or metadata-only notifications on an already-watched
                // directory (such as macOS FSEvents delivering a delayed `mkdir` event after
                // `watch()` starts) do not revoke checkout ownership; delete/rename+recreate also
                // emits a `structural` event, while `.git`/admin children still trigger via
                // `child_triggers`.
                let directory_revoking = !matches!(
                    event.kind,
                    EventKind::Create(notify::event::CreateKind::Folder)
                        | EventKind::Modify(notify::event::ModifyKind::Metadata(_))
                );
                let mut map = subscriptions.lock().unwrap();
                let mut matched = Vec::new();
                let mut newly_stale = Vec::new();
                for raw_path in &event.paths {
                    let simplified = crate::fs_util::paths::simplify(raw_path);
                    let path_key = WatchKey::from_path(&simplified);
                    let parent = simplified.parent();
                    let child_triggers =
                        is_git_or_admin_entry(&simplified) || (structural && parent.is_some_and(is_worktrees_dir));

                    // Exact match: the watched directory itself changed/was removed/renamed.
                    if directory_revoking && let Some(ids) = map.by_path.get(&path_key) {
                        collect_ids(&map, ids, &mut matched);
                    }
                    if structural && map.watched_paths.contains(&path_key) {
                        newly_stale.push(path_key.clone());
                    }

                    // Direct child match: NonRecursive watches report `<dir>/<child>`.
                    if child_triggers
                        && let Some(parent_path) = parent
                        && let Some(ids) = map.by_path.get(&WatchKey::from_path(parent_path))
                    {
                        collect_ids(&map, ids, &mut matched);
                    }

                    // Ancestor match (unconditional so renaming/removing `<repo>/.codenomad` still
                    // revokes `<repo>/.codenomad/worktrees/<wt>` even when `<repo>` is also watched,
                    // and marks watched paths stale even if `by_path` is transiently empty).
                    if directory_revoking {
                        for target in &map.watched_paths {
                            if target.is_strict_descendant_of(&path_key) {
                                if let Some(ids) = map.by_path.get(target) {
                                    collect_ids(&map, ids, &mut matched);
                                }
                                if structural {
                                    newly_stale.push(target.clone());
                                }
                            }
                        }
                    }
                }
                map.stale_paths.extend(newly_stale);
                matched
            }
        }
    };
    for sub in to_trip {
        sub.trip();
    }
}
