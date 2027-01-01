//! Git of an owned checkout. Probes use bounded slots; explicit mutations use
//! the user's Git configuration.
mod branches;
mod discard;
mod history;
mod index_lock;
#[cfg(test)]
mod p95_tests;
mod preview;
mod repository_source;
mod scoped_commit;
pub(crate) mod signals;
mod stage_scope;
mod status_read;
mod unstage;
mod user_command;
pub(crate) mod work_items;

pub fn routes() -> axum::Router<Shared> {
    use axum::routing::{get, post};
    axum::Router::new()
        .route("/api/workspaces/{id}/git-branches", get(branches::list))
        .route("/api/workspaces/{id}/repository-source", get(repository_source::read))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-status", get(status_read::status))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-diff", get(status_read::diff))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-history", get(history::history))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-history/{commit}", get(history::commit_details))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-stage", post(stage))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-stage/literal", post(stage))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-unstage", post(unstage))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-unstage/literal", post(unstage))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-discard", post(discard::legacy_discard))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-discard/confirmed", post(discard::confirmed_discard))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-commit", post(commit))
        .route("/api/workspaces/{id}/worktrees/{slug}/git-commit-amend/{head}", post(commit_amend))
        .route("/api/workspaces/{id}/git-init", post(init))
}

use crate::git_exec::config_guard;
#[cfg(test)]
pub use crate::git_exec::filter_disables;
pub(crate) use crate::git_exec::hooks;
#[cfg(test)]
pub(crate) use crate::git_exec::test_git_serial;
use crate::git_exec::{
    GitPhaseTimer, SLOTS, conflict, current_git_timing, log_git_debug, missing_git, run_on_slot, run_prefix,
};
#[cfg(test)]
pub(crate) use crate::git_exec::{GitTiming, is_missing_git, with_timing};
pub use crate::git_exec::{Output, bad, command, empty_hooks, run, run_with_stdin, sha};

use crate::{Error, Shared, Workspace, error, fs_util, worktrees};
use axum::{
    Json,
    extract::{Path as Route, State},
    http::StatusCode as Status,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, sync::LazyLock, time::Duration};
use tokio::process::Command;

const TWO_MIB: usize = 2 * 1024 * 1024;
fn path_text(bytes: Vec<u8>) -> Result<String, Error> {
    String::from_utf8(bytes).map_err(|_| bad("Git returned a filename that cannot be represented as UTF-8"))
}

fn coded(status: Status, msg: &str, code: &str) -> Error {
    (status, Json(json!({"error":msg,"code":code})))
}

pub async fn repo(app: &crate::App, id: &str, slug: &str) -> Result<Workspace, Error> {
    Ok(repo_target(app, id, slug).await?.0)
}

async fn target_tree_live(cat: &std::sync::Arc<crate::worktrees::linked::Catalogue>, slug: &str) -> bool {
    if slug == "root" {
        match cat.get("root") {
            Ok(t) if t.identity_verified_by_root_layout() => true,
            Ok(t) if t.direct_folder() => {
                let cat_clone = std::sync::Arc::clone(cat);
                tokio::task::spawn_blocking(move || {
                    cat_clone.get("root").ok().is_some_and(crate::worktrees::linked::Tree::path_identity_live)
                })
                .await
                .unwrap_or(false)
            }
            _ => false,
        }
    } else if cat.get(slug).ok().is_some_and(crate::worktrees::linked::Tree::direct_folder) {
        let cat_clone = std::sync::Arc::clone(cat);
        let slug_owned = slug.to_owned();
        tokio::task::spawn_blocking(move || {
            cat_clone
                .get(&slug_owned)
                .ok()
                .zip(cat_clone.get("root").ok())
                .is_some_and(|(t, root)| t.contains_live_with_verified_root(root))
        })
        .await
        .unwrap_or(false)
    } else {
        false
    }
}

pub(super) async fn repo_target(
    app: &crate::App,
    id: &str,
    slug: &str,
) -> Result<(Workspace, crate::worktrees::linked::Tree, Workspace), Error> {
    let w = app.workspace(id)?;
    if !crate::worktrees::linked::is_http_inventory_warm(app, w.id)
        && let Ok(hit) = Box::pin(crate::diagnostics::suppress(crate::worktrees::linked::http_read(
            app,
            &w,
            crate::worktrees::linked::ReadMode::Registered,
        )))
        .await
    {
        match hit.snapshot {
            crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(missing_git()),
            crate::worktrees::linked::HttpSnapshot::NonGit => {
                let appeared = if hit.from_cache {
                    let dot_git = w.path.join(".git");
                    tokio::task::spawn_blocking(move || std::fs::symlink_metadata(&dot_git).is_ok())
                        .await
                        .unwrap_or(false)
                } else {
                    false
                };
                if !appeared {
                    return Err(bad("Workspace is not a Git repository"));
                }
            }
            crate::worktrees::linked::HttpSnapshot::Git(cat) => {
                // `http_read(ReadMode::Registered)` already verified `cat.root_live_for(&opened)`
                // on every cached `HttpSnapshot::Git` hit; only verify the target tree when the
                // verified root layout does not already cover it.
                let tree_ok = if hit.from_cache {
                    target_tree_live(&cat, slug).await
                } else {
                    cat.get(slug).ok().is_some_and(crate::worktrees::linked::Tree::direct_folder)
                };
                if tree_ok && let Ok(tree) = cat.get(slug) {
                    let origin = w.clone();
                    return Ok((crate::worktrees::linked::scope(w, tree), tree.clone(), origin));
                }
                if !hit.registered_only && !hit.from_cache {
                    cat.get(slug)?;
                    return Err(error(Status::NOT_FOUND, "Worktree folder is missing"));
                }
            }
        }
    }
    let hit =
        Box::pin(crate::worktrees::linked::http_read(app, &w, crate::worktrees::linked::ReadMode::Validated)).await?;
    let hit = if hit.from_cache && matches!(hit.snapshot, crate::worktrees::linked::HttpSnapshot::NonGit) {
        let dot_git = w.path.join(".git");
        let appeared =
            tokio::task::spawn_blocking(move || std::fs::symlink_metadata(&dot_git).is_ok()).await.unwrap_or(false);
        if appeared {
            Box::pin(crate::worktrees::linked::http_read(app, &w, crate::worktrees::linked::ReadMode::Fresh)).await?
        } else {
            hit
        }
    } else {
        hit
    };
    let mut cat = match hit.snapshot {
        crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(missing_git()),
        crate::worktrees::linked::HttpSnapshot::NonGit => return Err(bad("Workspace is not a Git repository")),
        crate::worktrees::linked::HttpSnapshot::Git(cat) => cat,
    };
    if hit.from_cache {
        // `http_read(ReadMode::Validated)` already verified `cat.root_live_for(&opened)` on every
        // cached `HttpSnapshot::Git` hit; only verify the target tree when the verified root layout
        // does not already cover it (subfolder root or linked sibling).
        let missing_slug = cat.get(slug).is_err();
        let tree_ok = !missing_slug && target_tree_live(&cat, slug).await;
        let admin_changed = if missing_slug && hit.refreshed_on_miss {
            let c = std::sync::Arc::clone(&cat);
            tokio::task::spawn_blocking(move || c.worktrees_admin_changed()).await.unwrap_or(false)
        } else {
            false
        };
        if !tree_ok && (!missing_slug || !hit.refreshed_on_miss || admin_changed) {
            let retry_mode = if missing_slug {
                crate::worktrees::linked::ReadMode::RefreshOnMiss(hit.generation)
            } else {
                crate::worktrees::linked::ReadMode::Fresh
            };
            let fresh = Box::pin(crate::worktrees::linked::http_read(app, &w, retry_mode)).await?;
            cat = match fresh.snapshot {
                crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(missing_git()),
                crate::worktrees::linked::HttpSnapshot::NonGit => {
                    return Err(bad("Workspace is not a Git repository"));
                }
                crate::worktrees::linked::HttpSnapshot::Git(cat) => cat,
            };
            if fresh.from_cache {
                let still_live = if slug == "root"
                    && cat
                        .get("root")
                        .ok()
                        .is_some_and(crate::worktrees::linked::Tree::identity_verified_by_root_layout)
                {
                    true
                } else {
                    let cat_clone = std::sync::Arc::clone(&cat);
                    let slug_owned = slug.to_owned();
                    tokio::task::spawn_blocking(move || {
                        cat_clone.get(&slug_owned).ok().is_none_or(|t| {
                            if slug_owned == "root" {
                                t.path_identity_live()
                            } else {
                                cat_clone.get("root").ok().is_some_and(|root| t.contains_live_with_verified_root(root))
                            }
                        })
                    })
                    .await
                    .unwrap_or(false)
                };
                if !still_live {
                    let forced = Box::pin(crate::worktrees::linked::http_read(
                        app,
                        &w,
                        crate::worktrees::linked::ReadMode::Fresh,
                    ))
                    .await?;
                    cat = match forced.snapshot {
                        crate::worktrees::linked::HttpSnapshot::MissingGit => return Err(missing_git()),
                        crate::worktrees::linked::HttpSnapshot::NonGit => {
                            return Err(bad("Workspace is not a Git repository"));
                        }
                        crate::worktrees::linked::HttpSnapshot::Git(cat) => cat,
                    };
                }
            }
        }
    }
    let tree = cat.get(slug)?;
    if !tree.direct_folder() {
        return Err(error(Status::NOT_FOUND, "Worktree folder is missing"));
    }
    let origin = w.clone();
    Ok((crate::worktrees::linked::scope(w, tree), tree.clone(), origin))
}
fn notify(app: &crate::App, opened: &Path, directory: &Path, registered: &Path) {
    worktrees::emit_git_changed(app, opened, directory, registered);
}
#[derive(Deserialize)]
pub struct Paths {
    paths: Vec<String>,
}
pub async fn stage(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Json(body): Json<Paths>,
) -> Result<Json<Value>, Error> {
    paths(app, id, slug, body.paths, true).await
}
pub async fn unstage(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Json(body): Json<Paths>,
) -> Result<Json<Value>, Error> {
    paths(app, id, slug, body.paths, false).await
}
async fn apply_paths_with(
    dir: &Path,
    stage: bool,
    validated: &[String],
    verify_live: impl Fn() -> Result<(), Error>,
    configure: impl Fn(&mut Command),
) -> Result<(), Error> {
    if !stage {
        return unstage::restore(dir, validated, verify_live, configure).await;
    }
    // Exact names under Git's index lock. Never pass --replace: an
    // unselected colliding ancestor or descendant must survive too.
    let (stdin_bytes, allow_remove) = stage_scope::stage_input(dir, validated).await?;
    verify_live()?;
    let mut cmd = user_command::literal_command(dir, &["update-index", "--add"]);
    if allow_remove {
        cmd.arg("--remove");
    }
    cmd.args(["-z", "--stdin"]);
    configure(&mut cmd);
    user_command::execute_with_stdin(cmd, stdin_bytes).await?.mutation()
}

async fn paths(app: Shared, id: String, slug: String, items: Vec<String>, stage: bool) -> Result<Json<Value>, Error> {
    if items.is_empty() {
        return Err(bad("Invalid path count"));
    }
    let (w, tree, origin) = repo_target(&app, &id, &slug).await?;
    let admitted = crate::worktrees::fence::admit(&[crate::worktrees::fence::identity(tree.registered())])?;
    if !app.workspace_current(&origin) {
        return Err(crate::not_found());
    }
    let w_check = w.clone();
    let (validated, dir_candidates) = tokio::task::spawn_blocking(move || -> Result<_, Error> {
        fs_util::root(&w_check)?;
        let mut seen = std::collections::HashSet::with_capacity(items.len());
        let mut validated = Vec::with_capacity(items.len());
        let mut dir_candidates = Vec::new();
        for p in items {
            let p = fs_util::git_relative(&p)?;
            crate::fs_util::links::guard(&w_check.path, &p)?;
            if seen.insert(p.clone()) {
                // Check directories against gitlinks and selected file/directory replacements.
                if std::fs::symlink_metadata(crate::fs_util::links::target(&w_check.path, &p)).is_ok_and(|m| m.is_dir())
                {
                    dir_candidates.push(p.clone());
                }
                validated.push(p);
            }
        }
        Ok((validated, dir_candidates))
    })
    .await
    .map_err(|_| bad("Selected path is unavailable"))??;
    tokio::spawn(async move {
        let _admitted = admitted;
        let root = user_command::run(&w.path, &["rev-parse", "--show-toplevel"]).await?;
        let root_raw = root.text();
        let root_text = crate::fs_util::paths::normalize_git_output(root_raw.trim_end_matches(['\r', '\n']));
        if root.code != 0
            || !crate::fs_util::paths::admits_for(Path::new(""), &w.path, root_text.as_ref())
            || crate::fs_util::paths::canonicalize(root_text.as_ref()).as_deref().ok() != Some(tree.registered())
            || !tree.contains_live(&w.path)
            || !app.workspace_current(&origin)
        {
            return Err(conflict("Worktree changed"));
        }
        stage_scope::check(&w.path, &validated, &dir_candidates, stage).await?;
        apply_paths_with(
            &w.path,
            stage,
            &validated,
            || {
                if !tree.contains_live(&w.path) || !app.workspace_current(&origin) {
                    return Err(conflict("Worktree changed"));
                }
                Ok(())
            },
            |_| {},
        )
        .await?;
        notify(&app, &origin.path, &w.path, tree.registered());
        Ok(Json(json!({"ok":true})))
    })
    .await
    .map_err(|_| conflict("Git outcome unavailable"))?
}
async fn head_exists(path: &Path) -> Result<bool, Error> {
    let out = user_command::run(path, &["rev-parse", "--verify", "--quiet", "HEAD"]).await?;
    if out.code == 0 {
        Ok(true)
    } else if out.code == 1 && out.err.is_empty() {
        Ok(false)
    } else {
        Err(bad("Git read failed"))
    }
}
#[derive(Deserialize)]
pub struct Commit {
    message: String,
}
#[derive(Deserialize)]
pub struct Amend {
    message: String,
    reference: String,
}
pub async fn commit(
    State(app): State<Shared>,
    Route((id, slug)): Route<(String, String)>,
    Json(body): Json<Commit>,
) -> Result<Json<Value>, Error> {
    commit_inner(app, id, slug, body.message, None).await
}
pub async fn commit_amend(
    State(app): State<Shared>,
    Route((id, slug, head)): Route<(String, String, String)>,
    Json(body): Json<Amend>,
) -> Result<Json<Value>, Error> {
    if !sha(&head) {
        return Err(bad("Invalid commit ID"));
    }
    commit_inner(app, id, slug, body.message, Some((head, body.reference))).await
}
async fn commit_inner(
    app: Shared,
    id: String,
    slug: String,
    raw_message: String,
    amend_head: Option<(String, String)>,
) -> Result<Json<Value>, Error> {
    let message = raw_message.trim();
    if message.is_empty() || message.len() > 16384 || message.contains('\0') {
        return Err(bad("Invalid commit message"));
    }
    let (w, tree, origin) = repo_target(&app, &id, &slug).await?;
    let admitted = crate::worktrees::fence::admit(&[crate::worktrees::fence::identity(tree.registered())])?;
    if !app.workspace_current(&origin) {
        return Err(crate::not_found());
    }
    if !tree.contains_live(&w.path) {
        return Err(error(Status::CONFLICT, "Worktree changed"));
    }
    let message = message.to_owned();
    tokio::spawn(async move {
        let _admitted = admitted;
        let root = user_command::run(&w.path, &["rev-parse", "--show-toplevel"]).await?.ok()?;
        let root_raw = root.text();
        let root_text = crate::fs_util::paths::normalize_git_output(root_raw.trim());
        if !crate::fs_util::paths::admits_for(Path::new(""), &w.path, root_text.as_ref())
            || crate::fs_util::paths::canonicalize(root_text.as_ref()).as_deref().ok() != Some(tree.registered())
            || !tree.contains_live(&w.path)
            || !app.workspace_current(&origin)
        {
            return Err(conflict("Worktree changed"));
        }
        let prefix = if w.path != tree.registered() {
            let prefix = w.path.strip_prefix(tree.registered()).map_err(|_| conflict("Worktree changed"))?;
            Some(prefix)
        } else {
            None
        };
        let expected = amend_head.as_ref().map(|(head, reference)| (head.as_str(), reference.as_str()));
        let published = if prefix.is_some() || expected.is_some() {
            Some(scoped_commit::commit(&w.path, prefix, &app.data, &message, expected).await?)
        } else {
            user_command::run(&w.path, &["commit", "-m", &message]).await?.mutation()?;
            None
        };
        notify(&app, &origin.path, &w.path, tree.registered());
        let mut ack = json!({"ok":true});
        if let Some(head) = published {
            ack["commitSha"] = json!(head);
        } else if let Ok(head) = user_command::run(&w.path, &["rev-parse", "HEAD"]).await
            && head.code == 0
            && sha(head.text().trim())
        {
            ack["commitSha"] = json!(head.text().trim());
        }
        Ok(Json(ack))
    })
    .await
    .map_err(|_| conflict("Git outcome unavailable"))?
}
#[derive(Deserialize)]
pub struct Init {
    directory: String,
}
struct GitInitReservation(String);

impl Drop for GitInitReservation {
    fn drop(&mut self) {
        let mut active = GIT_INIT_ACTIVE.lock().unwrap();
        if let Some(pos) = active.iter().position(|entry| entry == &self.0) {
            active.remove(pos);
        }
    }
}

static GIT_INIT_ACTIVE: LazyLock<std::sync::Mutex<Vec<String>>> = LazyLock::new(Default::default);

fn git_init_paths_overlap(left: &str, right: &str) -> bool {
    let contains = |root: &str, target: &str| {
        target == root
            || (target.starts_with(root) && (root.ends_with('/') || target.as_bytes().get(root.len()) == Some(&b'/')))
    };
    contains(left, right) || contains(right, left)
}

fn reserve_git_init(path: &Path) -> Result<GitInitReservation, Error> {
    let key = crate::worktrees::fence::normalize(&crate::worktrees::fence::identity(path));
    let mut active = GIT_INIT_ACTIVE.lock().unwrap();
    if active.iter().any(|existing| git_init_paths_overlap(existing, &key)) {
        return Err(coded(Status::CONFLICT, "Git initialization is already in progress", "git_init_in_progress"));
    }
    active.push(key.clone());
    Ok(GitInitReservation(key))
}

pub async fn init(
    State(app): State<Shared>,
    Route(id): Route<String>,
    axum::Extension(principal): axum::Extension<crate::auth::Principal>,
    Json(body): Json<Init>,
) -> Result<Json<Value>, Error> {
    principal.live()?;
    let w = app.workspace(&id)?;
    let mismatch =
        || coded(Status::CONFLICT, "Only the opened folder can be initialized", "git_init_directory_mismatch");
    let exists = || coded(Status::CONFLICT, "Folder already belongs to a Git repository", "git_init_repository_exists");
    let fail = || coded(Status::BAD_GATEWAY, "Git initialization failed", "git_init_failed");
    let requested = body.directory;
    let w_for_check = w.clone();
    let identity = tokio::task::spawn_blocking(move || {
        fs_util::directory(&w_for_check, Some(&requested)).map_err(|_| ())?;
        fs_util::host_identity(&w_for_check.path).map_err(|_| ())
    })
    .await
    .map_err(|_| mismatch())?
    .map_err(|_| mismatch())?;
    let _admitted = crate::worktrees::fence::admit(&[crate::worktrees::fence::identity(&w.path)])?;
    let _init_guard = reserve_git_init(&w.path)?;
    match worktrees::root_only(&w).await? {
        None => return Err(exists()),
        Some(false) => return Err(missing_git()),
        Some(true) => {}
    }
    let native = w.location["directory"].as_str().ok_or_else(mismatch)?.to_owned();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let endpoint = app.native.acquire(deadline).await.map_err(|_| fail())?;
    let current = app
        .native
        .request_at(&endpoint, reqwest::Method::GET, "/api/location")
        .query(&[("location[directory]", native.as_str())])
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .map_err(|_| fail())?
        .error_for_status()
        .map_err(|_| fail())?
        .json::<Value>()
        .await
        .map_err(|_| fail())?;
    let target = current["project"]["directory"].as_str().ok_or_else(mismatch)?.to_owned();
    match worktrees::root_only(&w).await? {
        None => return Err(exists()),
        Some(false) => return Err(missing_git()),
        Some(true) => {}
    }
    let w_for_recheck = w.clone();
    let expected_identity = identity.clone();
    tokio::task::spawn_blocking(move || {
        fs_util::directory(&w_for_recheck, Some(&target)).map_err(|_| ())?;
        if fs_util::host_identity(&w_for_recheck.path).ok().as_ref() != Some(&expected_identity) {
            return Err(());
        }
        Ok(())
    })
    .await
    .map_err(|_| mismatch())?
    .map_err(|_| mismatch())?;
    if !app.workspace_current(&w) {
        return Err(crate::not_found());
    }
    if !app.native.current(&endpoint) {
        return Err(fail());
    }
    principal.live()?;
    // Run the mutating native `vcs.init` and post-init cache invalidation/notifications inside a
    // detached task so a client disconnect mid-init cannot leave stale `NonGit` cache entries.
    tokio::spawn(async move {
        let _admitted = _admitted;
        let _init_guard = _init_guard;
        if !app.workspace_current(&w) {
            return Err(crate::not_found());
        }
        if !app.native.current(&endpoint) {
            return Err(fail());
        }
        principal.live()?;
        let invalidate = worktrees::linked::blocking_invalidation(&app);
        let response = app
            .native
            .request_at(&endpoint, reqwest::Method::POST, "/api/vcs/init")
            .query(&[("location[directory]", native.as_str()), ("provider", "git")])
            .timeout(Duration::from_secs(15))
            .send()
            .await
            .map_err(|_| fail())?;
        match response.status().as_u16() {
            200..=299 => {
                worktrees::linked::invalidate_blocking(&app);
                invalidate.disarm();
                worktrees::linked::emit_git_init_changed(&app, &w.path).await;
                Ok(Json(json!({"ok":true})))
            }
            409 => Err(exists()),
            501 => Err(coded(Status::NOT_IMPLEMENTED, "Git initialization is unsupported", "git_init_unsupported")),
            _ => Err(fail()),
        }
    })
    .await
    .map_err(|_| fail())?
}

#[cfg(test)]
mod tests;
