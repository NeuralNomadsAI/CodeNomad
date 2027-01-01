//! Sibling checkout verification, tree projection, and final catalogue stability checks.
use std::{
    collections::HashSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use sha2::{Digest, Sha256};

use super::{
    config,
    layout::{Physical, config_changed_error, git_layout_gone, inventory_read},
    scan,
    timing::{Phase, ScanPhases},
    tree::Tree,
};
use crate::{
    Error,
    worktrees::linked::{conflict, host, native_error},
};

pub(in crate::worktrees) fn checkout_slug(check: &Physical) -> Result<String, Error> {
    // A confirmation follows the physical checkout across commits, never its replacement.
    let mut hash = Sha256::new();
    for (path, id) in check.checkout_identity() {
        hash.update(host(path)?);
        hash.update([0]);
        hash.update(id);
        hash.update([0]);
    }
    let digest = format!("{:x}", hash.finalize());
    Ok(format!("worktree-{}", &digest[..20]))
}

pub(super) async fn verify_sibling_checkouts(
    scope: &Path,
    local: &Physical,
    main: &Physical,
    verifier: scan::RootVerifier,
    candidates: Vec<(String, PathBuf, String)>,
    phases: &mut ScanPhases,
) -> Result<Vec<(String, PathBuf, String, Physical)>, Error> {
    phases.enter(Phase::Siblings);
    let fallback_timing = phases.fallback.clone();
    Ok(scan::bounded(candidates, |(service_root, root, meta)| {
        let fallback_timing = fallback_timing.clone();
        async move {
            let check = if root == local.root {
                local.clone()
            } else if root == main.root {
                main.clone()
            } else {
                let Some(check) =
                    scan::sibling_checkout(&root, scope, verifier, Some(fallback_timing.as_ref())).await?
                else {
                    return Ok(None);
                };
                check
            };
            Ok((check.root == root && check.common == local.common && check.common_id == local.common_id).then_some((
                service_root,
                root,
                meta,
                check,
            )))
        }
    })
    .await?
    .into_iter()
    .flatten()
    .collect())
}

pub(super) async fn project_trees(
    scope: &Path,
    local: &Physical,
    native_dir: &str,
    tail: &Path,
    verified_roots: Vec<(String, PathBuf, String, Physical)>,
    phases: &mut ScanPhases,
) -> Result<Vec<Tree>, Error> {
    phases.enter(Phase::Project);
    let local_common = local.clone();
    let common_live = inventory_read(move || local_common.live_common()).await.map_err(|_| native_error())?;
    let repo_layouts: Arc<Vec<Physical>> =
        Arc::new(verified_roots.iter().map(|(_, _, _, check)| check.clone()).collect());
    let tail_empty = tail.as_os_str().is_empty();
    Ok(scan::bounded(verified_roots, |(service_root, root, meta, check)| {
        let opened = root == local.root;
        let check = if opened { local.clone() } else { check };
        let repo_layouts = repo_layouts.clone();
        let shares_common = common_live
            && check.common == local.common
            && check.common_id == local.common_id
            && check.stamp[0] == local.stamp[0];
        async move {
            let service_root = service_root.as_str();
            let meta = meta.as_str();
            let projected = if tail_empty { root.clone() } else { root.join(tail) };
            let (check, tree_path, id, projected_link, nested_missing) = {
                let root = root.clone();
                let projected = projected.clone();
                let scope = scope.to_path_buf();
                match inventory_read(move || {
                    let is_live = if shares_common { check.live_with_verified_common() } else { check.live() };
                    if !is_live {
                        // A layout that vanished mid-scan is omitted; a config change rejects the
                        // whole scan rather than publishing a partial inventory (TS `git-worktrees.ts:128-135`).
                        return if git_layout_gone(&root) { Ok(None) } else { Err(config_changed_error()) };
                    }
                    let (tree_path, id, projected_link, nested_missing) = if tail_empty {
                        (projected, Some(check.root_id.clone()), None, false)
                    } else {
                        match crate::fs_util::paths::canonicalize(&projected) {
                            Ok(real) if real == projected && real.is_dir() => {
                                match crate::fs_util::directory_identity(&projected) {
                                    Ok(value) => (projected, Some(value), None, false),
                                    Err(_) if !opened && !root.starts_with(&scope) => (projected, None, None, true),
                                    Err(_) => return Err(native_error()),
                                }
                            }
                            // TS resolves a sibling worktree's symlinked projected subfolder and admits it
                            // for media/history ownership when its target stays inside a verified worktree
                            // of the same repo (`manager.ts:582-605`, `worktree-directory.ts:248-278`).
                            // When its target lies outside verified checkouts or outside `scope`, TS still
                            // keeps the sibling checkout descriptor in `/worktrees` with
                            // `nestedFolderMissing: false` (`native-worktrees.ts:159-181`) while ownership
                            // refuses the foreign target.
                            Ok(real) if !opened && real.is_dir() => {
                                if real.starts_with(&scope)
                                    && let Some(target_layout) = repo_layouts
                                        .iter()
                                        .filter(|layout| real.starts_with(&layout.root))
                                        .max_by_key(|layout| layout.root.as_os_str().len())
                                {
                                    match crate::fs_util::directory_identity(&real) {
                                        Ok(value) => (
                                            projected.clone(),
                                            None,
                                            Some(Box::new((projected, real, target_layout.clone(), value))),
                                            false,
                                        ),
                                        Err(_) => return Ok(None),
                                    }
                                } else {
                                    (projected, None, None, false)
                                }
                            }
                            Ok(real) if !opened && (real.is_file() || !root.starts_with(&scope)) => {
                                (projected, None, None, true)
                            }
                            Ok(_) if !opened => return Ok(None),
                            Ok(_) => return Err(conflict("Projected worktree directory is not physically owned")),
                            Err(_) => (projected, None, None, true),
                        }
                    };
                    Ok(Some((check, tree_path, id, projected_link, nested_missing)))
                })
                .await
                .map_err(|_| native_error())??
                {
                    Some(tuple) => tuple,
                    None => return Ok(None),
                }
            };
            let service = if opened {
                native_dir.to_string()
            } else if tail.as_os_str().is_empty() {
                service_root.to_string()
            } else {
                Path::new(service_root).join(tail).to_str().ok_or_else(|| native_error())?.into()
            };
            let slug = if opened { "root".into() } else { checkout_slug(&check)? };
            let field = |prefix: &str| meta.split('\0').find_map(|s| s.strip_prefix(prefix)).map(str::to_owned);
            let locked = meta.split('\0').any(|s| s == "locked" || s.starts_with("locked "));
            Ok(Some(Tree {
                path: tree_path,
                service,
                slug,
                identity: id.clone(),
                nested_missing,
                service_root: service_root.into(),
                removable: !opened && !locked && check.admin != check.common,
                layout: check,
                projected_link,
                branch: field("branch refs/heads/"),
                head: field("HEAD ").filter(|s| s.bytes().any(|b| b != b'0')),
            }))
        }
    })
    .await?
    .into_iter()
    .flatten()
    .collect())
}

pub(super) async fn verify_catalogue_stable(
    local: &Physical,
    main: &Physical,
    checked: &[Tree],
    config: &config::EffectiveConfig,
    phases: &mut ScanPhases,
) -> Result<(), Error> {
    // The filesystem path still depends on shared, global and included Git
    // configuration. Recheck it and the individual layout stamps before publication.
    phases.enter(Phase::ConfigAfter);
    let mut seen_layouts = HashSet::new();
    let layouts: Vec<Physical> = std::iter::once(local.clone())
        .chain(std::iter::once(main.clone()))
        .chain(checked.iter().map(|t| t.layout.clone()))
        .filter(|layout| seen_layouts.insert((layout.root.clone(), layout.admin.clone())))
        .collect();
    let config_after_fut = async {
        let started = std::time::Instant::now();
        if !config.verify_unchanged(&local.root).await? {
            return Err(config_changed_error());
        }
        Ok::<_, Error>(started.elapsed())
    };
    let final_live_fut = ScanPhases::sibling(Some(phases), Phase::FinalLive, async {
        let started = std::time::Instant::now();
        let local_common = local.clone();
        if !inventory_read(move || local_common.live_common()).await.map_err(|_| native_error())? {
            return Err(config_changed_error());
        }
        let shared_common = (local.common.clone(), local.common_id.clone(), local.stamp[0].clone());
        scan::bounded(layouts, |layout| {
            let shares_common = layout.common == shared_common.0
                && layout.common_id == shared_common.1
                && layout.stamp[0] == shared_common.2;
            async move {
                let ok = inventory_read(
                    move || {
                        if shares_common { layout.live_with_verified_common() } else { layout.live() }
                    },
                )
                .await
                .map_err(|_| native_error())?;
                if ok { Ok(()) } else { Err(config_changed_error()) }
            }
        })
        .await?;
        Ok::<_, Error>(started.elapsed())
    });
    match tokio::try_join!(Box::pin(config_after_fut), Box::pin(final_live_fut)) {
        Ok((cfg_elapsed, live_elapsed)) => {
            phases.clear_active();
            phases.record(Phase::ConfigAfter, cfg_elapsed);
            phases.record(Phase::FinalLive, live_elapsed);
            Ok(())
        }
        Err(err) => Err(err),
    }
}
