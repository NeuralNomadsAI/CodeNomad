use super::{
    DeleteError, announce, blocking_invalidation, conflict, delete_worktree_at, git, host, invalid, native_at,
    native_error, physical_git,
};
use crate::worktrees::{fence, inventory};
use crate::{Error, Shared, error, fs_util};
use axum::{
    Json,
    extract::{Path as Route, State},
    http::{Method, StatusCode as Status},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Create {
    pub(super) slug: String,
    pub(super) branch: Option<String>,
    pub(super) from_slug: Option<String>,
}

pub async fn create(
    State(app): State<Shared>,
    Route(id): Route<String>,
    Json(input): Json<Create>,
) -> Result<(Status, Json<Value>), Error> {
    let branch = input.slug.trim();
    if branch == "root"
        || branch.starts_with('-')
        || branch.len() > 120
        || !crate::opencode::valid_id(branch)
            && !branch.bytes().all(|x| x.is_ascii_alphanumeric() || matches!(x, b'-' | b'_' | b'.' | b'/'))
        || input.branch.as_deref().is_some_and(|s| s.trim() != branch)
    {
        return Err(invalid("Invalid worktree branch"));
    }
    // Detach the mutation so an HTTP client disconnect mid-flight cannot leave a
    // half-created detached checkout or skip rollback/announcement.
    tokio::spawn(create_owned(app, id, branch.to_owned(), input.from_slug, None)).await.map_err(|_| native_error())?
}

pub(super) async fn create_owned(
    app: Shared,
    id: String,
    branch: String,
    from_slug: Option<String>,
    expected_revision: Option<String>,
) -> Result<(Status, Json<Value>), Error> {
    let branch = branch.as_str();
    let w = app.workspace(&id)?;
    let endpoint =
        app.native.acquire(tokio::time::Instant::now() + Duration::from_secs(30)).await.map_err(|_| native_error())?;
    let from_slug = from_slug.as_deref().unwrap_or("root");
    let catalogue = inventory::catalogue_at(&app, &w, true, Some(&endpoint), inventory::SCAN_TIMEOUT).await?;
    let from = catalogue.get(from_slug)?;
    if !from.creatable_source() {
        return Err(invalid("Source worktree not found"));
    }
    let mut paths: Vec<_> = catalogue.trees.iter().map(|tree| fence::identity(tree.registered())).collect();
    paths.push(fence::identity(&catalogue.parent));
    let _admitted = fence::enter(&paths).ok_or_else(|| conflict("A worktree is being removed"))?;
    let confirmed = inventory::catalogue_at(&app, &w, false, Some(&endpoint), inventory::SCAN_TIMEOUT).await?;
    if confirmed.get(from_slug).ok() != Some(from) || !from.source_live() {
        return Err(conflict("Source worktree changed"));
    }
    git(&w.path, &["check-ref-format", "--branch", branch]).await.map_err(|_| invalid("Invalid worktree branch"))?;
    let branch_ref = format!("refs/heads/{branch}");
    if git(&w.path, &["worktree", "list", "--porcelain", "-z"])
        .await?
        .split('\0')
        .any(|s| s == format!("branch {branch_ref}"))
    {
        return Err(invalid("Branch is already checked out"));
    }
    let branch_object =
        crate::git::run(&w.path, &["rev-parse", "--verify", "--quiet", &format!("{branch_ref}^{{commit}}")], 1024)
            .await?;
    let existing = branch_object.code == 0;
    if let Some(expected) = &expected_revision
        && (!existing || branch_object.text().trim() != expected)
    {
        return Err(conflict("The work item branch changed"));
    }
    let rev = if existing {
        branch_object.text().trim().to_owned()
    } else {
        from.head.clone().ok_or_else(|| invalid("Source worktree has no commit"))?
    };
    if !crate::git::sha(&rev) {
        return Err(native_error());
    }
    let relative = from.source_relative(&w.path, catalogue.get("root")?.registered()).ok_or_else(|| native_error())?;
    if !relative.as_os_str().is_empty() {
        let relative = host(&relative)?;
        #[cfg(windows)]
        let relative = relative.replace('\\', "/");
        let kind = git(from.registered(), &["cat-file", "-t", &format!("{rev}:{relative}")]).await.ok();
        if kind.as_deref().map(str::trim) != Some("tree") {
            let body = json!({"code": "nested_folder_unavailable",
                "error": "The starting commit does not track the workspace folder"});
            return Err((Status::CONFLICT, Json(body)));
        }
    }
    {
        let _exclude = fence::serialize(format!("worktree-exclude\n{}", fence::identity(&catalogue.main))).await;
        let mut main_workspace = w.clone();
        main_workspace.path = catalogue.main.clone();
        let into = fs_util::root(&main_workspace)?;
        for dir in [".codenomad", ".codenomad/worktrees"] {
            fs_util::contained(&into, dir, true)?;
            if !into.is_dir(dir) {
                into.create_dir(dir).map_err(|_| conflict("Unable to create worktree directory"))?;
            }
            if into.canonicalize(dir).ok().as_deref() != Some(Path::new(dir)) {
                return Err(conflict("Worktree parent was replaced"));
            }
        }
        // Ensure `.codenomad/worktrees/` is listed in the effective `info/exclude`, matching TS
        // `worktree-map.ts:6-21, 62-74`, `native-worktrees.ts:217-229`, and `worktrees.ts:359-364`:
        // ignore mkdir/read failures (e.g. unwritable info dir or directory at `info/exclude`), and
        // propagate only append failures as `400` before `POST /api/worktree`. Anchor every step
        // to the verified Git common directory via `cap_std` + Unix `O_NONBLOCK` + `fstat` so a
        // racing symlink at `info/` or FIFO at `exclude` can neither escape the repo nor block.
        let git_paths = git(
            &catalogue.main,
            &["rev-parse", "--path-format=absolute", "--git-common-dir", "--git-path", "info/exclude"],
        )
        .await;
        if let Ok(raw) = git_paths {
            let mut lines = raw.lines();
            if let (Some(common_raw), Some(exclude_raw)) = (lines.next(), lines.next()) {
                let common_norm = crate::fs_util::paths::normalize_git_output(common_raw.trim()).into_owned();
                let exclude_norm = crate::fs_util::paths::normalize_git_output(exclude_raw.trim()).into_owned();
                let anchor = w.path.clone();
                // Move `_exclude` into `spawn_blocking` so cancelling the request mid-write
                // never releases the serialization lock before the worker finishes.
                let exclude_updated = tokio::task::spawn_blocking(move || -> Result<(), Error> {
                    let _exclude_guard = _exclude;
                    if !crate::fs_util::paths::admits_for(std::path::Path::new(""), &anchor, &common_norm)
                        || !crate::fs_util::paths::admits_for(std::path::Path::new(""), &anchor, &exclude_norm)
                    {
                        return Ok(());
                    }
                    let common_path = PathBuf::from(&common_norm);
                    let exclude_path = PathBuf::from(&exclude_norm);
                    let Ok(common_canon) = crate::fs_util::paths::canonicalize(&common_path) else { return Ok(()) };
                    if !crate::fs_util::paths::admits_canonical(std::path::Path::new(""), &anchor, &common_canon) {
                        return Ok(());
                    }
                    let rel = match exclude_path
                        .strip_prefix(&common_path)
                        .or_else(|_| exclude_path.strip_prefix(&common_canon))
                    {
                        Ok(r) => r.to_path_buf(),
                        Err(_) => return Ok(()),
                    };
                    let mut comps = rel.components();
                    let (
                        Some(std::path::Component::Normal(info_comp)),
                        Some(std::path::Component::Normal(file_comp)),
                        None,
                    ) = (comps.next(), comps.next(), comps.next())
                    else {
                        return Ok(());
                    };
                    // Require the exact `info/exclude` components: if `<common_dir>/info` was an
                    // in-repo symlink already resolved by `git rev-parse --path-format=absolute`,
                    // `info_comp` will not be `"info"` and we refuse to follow it.
                    if info_comp != std::ffi::OsStr::new("info") || file_comp != std::ffi::OsStr::new("exclude") {
                        return Ok(());
                    }
                    let Ok(common_dir) =
                        cap_std::fs::Dir::open_ambient_dir(&common_canon, cap_std::ambient_authority())
                    else {
                        return Ok(());
                    };
                    // Match TS `worktree-map.ts:8-12`: ignore mkdir/open failure for `info/`.
                    // Refuse to follow an in-repo symlink at `info` so we never write outside the
                    // physical `info/` directory inside the verified Git common directory.
                    let _ = common_dir.create_dir(info_comp);
                    let Ok(info_meta) = common_dir.symlink_metadata(info_comp) else { return Ok(()) };
                    if !info_meta.is_dir() || info_meta.is_symlink() {
                        return Ok(());
                    }
                    let Ok(info) = common_dir.open_dir(info_comp) else { return Ok(()) };
                    #[cfg(unix)]
                    {
                        use cap_std::fs::MetadataExt;
                        let expected_info_path = common_canon.join(info_comp);
                        if crate::fs_util::paths::canonicalize(&expected_info_path).ok().as_deref()
                            != Some(expected_info_path.as_path())
                        {
                            return Ok(());
                        }
                        let Ok(opened_meta) = info.dir_metadata() else { return Ok(()) };
                        if opened_meta.dev() != info_meta.dev() || opened_meta.ino() != info_meta.ino() {
                            return Ok(());
                        }
                    }
                    #[cfg(windows)]
                    {
                        use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
                        use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;
                        let expected_info_path = common_canon.join(info_comp);
                        let handle = info.as_raw_handle();
                        let len = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, 0) };
                        if len == 0 {
                            return Ok(());
                        }
                        let mut buf = vec![0u16; len as usize];
                        let written = unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), len, 0) };
                        if written == 0 || written as usize >= buf.len() {
                            return Ok(());
                        }
                        let actual = crate::fs_util::paths::simplify(Path::new(&std::ffi::OsString::from_wide(
                            &buf[..written as usize],
                        )))
                        .into_owned();
                        if actual != expected_info_path {
                            return Ok(());
                        }
                    }
                    #[cfg(unix)]
                    let add_nonblock = |opts: &mut cap_std::fs::OpenOptions| {
                        use cap_std::fs::OpenOptionsExt;
                        #[cfg(any(
                            target_os = "macos",
                            target_os = "freebsd",
                            target_os = "openbsd",
                            target_os = "netbsd"
                        ))]
                        const O_NONBLOCK: i32 = 0x0004;
                        #[cfg(not(any(
                            target_os = "macos",
                            target_os = "freebsd",
                            target_os = "openbsd",
                            target_os = "netbsd"
                        )))]
                        const O_NONBLOCK: i32 = 0x0800;
                        opts.custom_flags(O_NONBLOCK);
                    };
                    // Match TS `worktree-map.ts:15-20`: missing file is empty; any other read failure
                    // (including a directory, symlink, or FIFO at `info/exclude`) returns without error.
                    let mut contents = Vec::new();
                    match info.symlink_metadata(file_comp) {
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Ok(m) if m.is_file() && !m.is_symlink() => {
                            let mut read_opts = cap_std::fs::OpenOptions::new();
                            read_opts.read(true);
                            #[cfg(unix)]
                            add_nonblock(&mut read_opts);
                            let Ok(mut reader) = info.open_with(file_comp, &read_opts) else { return Ok(()) };
                            if !reader.metadata().is_ok_and(|m| m.is_file()) {
                                return Ok(());
                            }
                            if (&mut reader).take(64 * 1024 + 1).read_to_end(&mut contents).is_err()
                                || contents.len() > 64 * 1024
                            {
                                return Ok(());
                            }
                        }
                        _ => return Ok(()),
                    }
                    let text = String::from_utf8_lossy(&contents);
                    if text.lines().any(|line| line.trim_end_matches('\r') == ".codenomad/worktrees/") {
                        return Ok(());
                    }
                    // Match TS `worktree-map.ts:21, 62-74`: append failure propagates as `400`.
                    let write_err = || error(Status::BAD_REQUEST, "Git exclude is unavailable");
                    let mut append_opts = cap_std::fs::OpenOptions::new();
                    append_opts.append(true).create(true);
                    #[cfg(unix)]
                    add_nonblock(&mut append_opts);
                    let mut writer = info.open_with(file_comp, &append_opts).map_err(|_| write_err())?;
                    if !writer.metadata().is_ok_and(|m| m.is_file()) {
                        return Err(write_err());
                    }
                    writer.write_all(b"\n# codenomad\n.codenomad/worktrees/\n").map_err(|_| write_err())?;
                    Ok(())
                })
                .await
                .map_err(|_| error(Status::BAD_REQUEST, "Git exclude is unavailable"))?;
                exclude_updated?;
            }
        }
    }
    let name = branch.replace('/', "-");
    let body = json!({"projectID": catalogue.project, "from": from.service_root, "branch": rev,
        "directory": catalogue.parent, "name": name});
    if !crate::sessions::permission_mode::workspace_current(&app, &w) {
        return Err(conflict("Workspace changed"));
    }
    let _invalidate = blocking_invalidation(&app);
    let created = native_at(&app, &endpoint, Method::POST, "/api/worktree", &[], Some(body), 64 * 1024).await?;
    let service = created["directory"].as_str().ok_or_else(|| native_error())?;
    let inside = |d: &PathBuf| *d != catalogue.parent && d.starts_with(&catalogue.parent);
    let created_root = physical_git(&app.scope, &catalogue.parent, service).filter(inside).ok_or_else(native_error)?;
    if catalogue.trees.iter().any(|tree| tree.registered() == created_root) {
        return Err(native_error());
    }
    let created_id = fs_util::directory_identity(&created_root).map_err(|_| native_error())?;
    let read_catalogue_once_retry = || async {
        match inventory::settlement_catalogue(&app, &w, &endpoint, &catalogue).await {
            Ok(cat) => Ok(cat),
            Err(err) if err.1["error"].as_str() == Some(inventory::CONFIG_CHANGED_ERROR) => {
                inventory::settlement_catalogue(&app, &w, &endpoint, &catalogue).await
            }
            Err(err) => Err(err),
        }
    };
    let confirmed = read_catalogue_once_retry().await?;
    let checkout = confirmed
        .by_registered(service)
        .filter(|t| {
            t.slug != "root"
                && t.registered() == created_root
                && fs_util::directory_identity(&created_root).as_ref().ok() == Some(&created_id)
                && t.head.as_deref() == Some(&rev)
        })
        .ok_or_else(|| native_error())?;
    #[cfg(test)]
    super::tests::start_after_inventory(checkout.registered());
    // A start command can attach HEAD after Git listed it as detached. Verify the commit again below.
    let head = crate::git::run(checkout.registered(), &["symbolic-ref", "--quiet", "HEAD"], 4096).await?;
    let detached = match head.code {
        1 if checkout.branch.is_none() => true,
        0 if head.text().trim() == branch_ref && checkout.branch.as_deref().is_none_or(|b| b == branch) => false,
        _ => return Err(conflict("Unable to attach the branch")),
    };
    let args = if existing { vec!["switch", "--", branch] } else { vec!["switch", "-c", branch] };
    if detached && git(checkout.registered(), &args).await.is_err() {
        let current = read_catalogue_once_retry().await?;
        if !current.by_registered(service).is_some_and(|tree| {
            tree.removable
                && tree.same_physical_checkout(checkout)
                && tree.head == checkout.head
                && tree.branch.is_none()
        }) {
            return Err(conflict("Unable to attach the branch"));
        }
        let rollback_deadline = tokio::time::Instant::now() + Duration::from_secs(60);
        delete_worktree_at(&app, &endpoint, &catalogue.project, service, false, rollback_deadline)
            .await
            .map_err(DeleteError::into_error)?;
        return Err(conflict("Unable to attach the branch"));
    }
    // Retry the final inventory read once ONLY on `WorktreeConfigChangedError` so a newly created
    // and attached worktree is not falsely reported as failed (TS `native-worktrees.ts:256-264`).
    let updated = read_catalogue_once_retry().await?;
    let row = updated
        .by_registered(service)
        .filter(|r| {
            r.same_physical_checkout(checkout) && r.branch.as_deref() == Some(branch) && r.head == checkout.head
        })
        .ok_or_else(|| native_error())?
        .public();
    announce(&app, &w);
    Ok((Status::CREATED, Json(row)))
}
