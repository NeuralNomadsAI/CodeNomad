//! Keeps a folder CodeNomad fills out of Git, through the repository's effective `info/exclude`.
use super::fence;
use crate::{Error, error, git_exec};
use axum::http::StatusCode as Status;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[derive(Debug, PartialEq)]
pub(crate) enum Exclusion {
    Listed,
    NotRepository,
    /// The file could not be found or read safely.
    Unavailable,
}

fn unavailable() -> Error {
    error(Status::BAD_REQUEST, "Git exclude is unavailable")
}

/// Lists `folder` (`a/b/`, relative to `directory`) once in the `info/exclude` of `directory`'s
/// repository; `.gitignore` is never touched. A UNC exclude file must share `anchor`'s server.
/// `Err`: the rule could not be appended.
pub(crate) async fn add(directory: &Path, anchor: &Path, folder: &str) -> Result<Exclusion, Error> {
    let args =
        ["rev-parse", "--path-format=absolute", "--git-common-dir", "--git-path", "info/exclude", "--show-prefix"];
    let Ok(found) = git_exec::run(directory, &args, 128 * 1024).await else { return Ok(Exclusion::Unavailable) };
    if found.not_a_repository() {
        return Ok(Exclusion::NotRepository);
    }
    // A lossy path would list a folder which does not exist.
    let Ok(text) = std::str::from_utf8(&found.bytes) else { return Ok(Exclusion::Unavailable) };
    // The prefix is an empty line at the top of a checkout.
    let [common, exclude, prefix] = text.lines().collect::<Vec<_>>()[..] else { return Ok(Exclusion::Unavailable) };
    if found.code != 0 {
        return Ok(Exclusion::Unavailable);
    }
    let common = crate::fs_util::paths::normalize_git_output(common.trim()).into_owned();
    let exclude = crate::fs_util::paths::normalize_git_output(exclude.trim()).into_owned();
    // Git anchors a pattern containing a slash at the checkout top: a folder below it names its way there.
    let mut rule = String::new();
    if !prefix.is_empty() {
        rule.push('/');
        for c in prefix.chars() {
            if matches!(c, '\\' | '*' | '?' | '[') {
                rule.push('\\');
            }
            rule.push(c);
        }
    }
    rule.push_str(folder);
    let lock = fence::serialize(format!("git-exclude\n{}", fence::identity(Path::new(&common)))).await;
    let anchor = anchor.to_owned();
    let listed = tokio::task::spawn_blocking(move || {
        // Held by the worker: cancelling the caller mid-write does not release it.
        let _lock = lock;
        append(&anchor, &common, &exclude, &rule)
    })
    .await
    .map_err(|_| unavailable())??;
    Ok(if listed { Exclusion::Listed } else { Exclusion::Unavailable })
}

/// Every step is anchored to the verified Git common directory via `cap_std` + Unix `O_NONBLOCK` +
/// `fstat`, so a racing symlink at `info/` or FIFO at `exclude` can neither escape the repo nor block.
/// `Ok(false)`: nothing safe to write to.
fn append(anchor: &Path, common: &str, exclude: &str, rule: &str) -> Result<bool, Error> {
    if !crate::fs_util::paths::admits_for(std::path::Path::new(""), anchor, common)
        || !crate::fs_util::paths::admits_for(std::path::Path::new(""), anchor, exclude)
    {
        return Ok(false);
    }
    let common_path = PathBuf::from(common);
    let exclude_path = PathBuf::from(exclude);
    let Ok(common_canon) = crate::fs_util::paths::canonicalize(&common_path) else { return Ok(false) };
    if !crate::fs_util::paths::admits_canonical(std::path::Path::new(""), anchor, &common_canon) {
        return Ok(false);
    }
    let rel = match exclude_path.strip_prefix(&common_path).or_else(|_| exclude_path.strip_prefix(&common_canon)) {
        Ok(r) => r.to_path_buf(),
        Err(_) => return Ok(false),
    };
    let mut comps = rel.components();
    let (Some(std::path::Component::Normal(info_comp)), Some(std::path::Component::Normal(file_comp)), None) =
        (comps.next(), comps.next(), comps.next())
    else {
        return Ok(false);
    };
    // Require the exact `info/exclude` components: if `<common_dir>/info` was an
    // in-repo symlink already resolved by `git rev-parse --path-format=absolute`,
    // `info_comp` will not be `"info"` and we refuse to follow it.
    if info_comp != std::ffi::OsStr::new("info") || file_comp != std::ffi::OsStr::new("exclude") {
        return Ok(false);
    }
    let Ok(common_dir) = cap_std::fs::Dir::open_ambient_dir(&common_canon, cap_std::ambient_authority()) else {
        return Ok(false);
    };
    // A failed mkdir is left to the open below. Refuse to follow an in-repo symlink at `info` so we never write outside the
    // physical `info/` directory inside the verified Git common directory.
    let _ = common_dir.create_dir(info_comp);
    let Ok(info_meta) = common_dir.symlink_metadata(info_comp) else { return Ok(false) };
    if !info_meta.is_dir() || info_meta.is_symlink() {
        return Ok(false);
    }
    let Ok(info) = common_dir.open_dir(info_comp) else { return Ok(false) };
    #[cfg(unix)]
    {
        use cap_std::fs::MetadataExt;
        let expected_info_path = common_canon.join(info_comp);
        if crate::fs_util::paths::canonicalize(&expected_info_path).ok().as_deref()
            != Some(expected_info_path.as_path())
        {
            return Ok(false);
        }
        let Ok(opened_meta) = info.dir_metadata() else { return Ok(false) };
        if opened_meta.dev() != info_meta.dev() || opened_meta.ino() != info_meta.ino() {
            return Ok(false);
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
            return Ok(false);
        }
        let mut buf = vec![0u16; len as usize];
        let written = unsafe { GetFinalPathNameByHandleW(handle, buf.as_mut_ptr(), len, 0) };
        if written == 0 || written as usize >= buf.len() {
            return Ok(false);
        }
        let actual =
            crate::fs_util::paths::simplify(Path::new(&std::ffi::OsString::from_wide(&buf[..written as usize])))
                .into_owned();
        if actual != expected_info_path {
            return Ok(false);
        }
    }
    #[cfg(unix)]
    let add_nonblock = |opts: &mut cap_std::fs::OpenOptions| {
        use cap_std::fs::OpenOptionsExt;
        #[cfg(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd"))]
        const O_NONBLOCK: i32 = 0x0004;
        #[cfg(not(any(target_os = "macos", target_os = "freebsd", target_os = "openbsd", target_os = "netbsd")))]
        const O_NONBLOCK: i32 = 0x0800;
        opts.custom_flags(O_NONBLOCK);
    };
    // A missing file is empty; a directory, symlink or FIFO at `info/exclude` is left alone.
    let mut contents = Vec::new();
    match info.symlink_metadata(file_comp) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Ok(m) if m.is_file() && !m.is_symlink() => {
            let mut read_opts = cap_std::fs::OpenOptions::new();
            read_opts.read(true);
            #[cfg(unix)]
            add_nonblock(&mut read_opts);
            let Ok(mut reader) = info.open_with(file_comp, &read_opts) else { return Ok(false) };
            if !reader.metadata().is_ok_and(|m| m.is_file()) {
                return Ok(false);
            }
            if (&mut reader).take(64 * 1024 + 1).read_to_end(&mut contents).is_err() || contents.len() > 64 * 1024 {
                return Ok(false);
            }
        }
        _ => return Ok(false),
    }
    let text = String::from_utf8_lossy(&contents);
    if text.lines().any(|line| line.trim_end_matches('\r') == rule) {
        return Ok(true);
    }
    let mut append_opts = cap_std::fs::OpenOptions::new();
    append_opts.append(true).create(true);
    #[cfg(unix)]
    add_nonblock(&mut append_opts);
    let mut writer = info.open_with(file_comp, &append_opts).map_err(|_| unavailable())?;
    if !writer.metadata().is_ok_and(|m| m.is_file()) {
        return Err(unavailable());
    }
    writer.write_all(format!("\n# codenomad\n{rule}\n").as_bytes()).map_err(|_| unavailable())?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const IMAGES: &str = ".codenomad/design/";

    fn git(dir: &Path, args: &[&str]) {
        let identity = ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"];
        let done = std::process::Command::new("git").args(identity).args(args).current_dir(dir).output().unwrap();
        assert!(done.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&done.stderr));
    }

    #[tokio::test]
    async fn the_rule_is_written_once_after_an_unterminated_line() {
        let repo = crate::shared::test_dir("exclude-once");
        git(&repo, &["init", "-q"]);
        let file = repo.join(".git/info/exclude");
        fs::write(&file, "foreign").unwrap();
        for _ in 0..2 {
            assert_eq!(add(&repo, &repo, IMAGES).await.unwrap(), Exclusion::Listed);
        }
        assert_eq!(fs::read_to_string(&file).unwrap(), "foreign\n# codenomad\n.codenomad/design/\n");
        assert!(!repo.join(".gitignore").exists());
        fs::remove_dir_all(repo).unwrap();
    }

    #[tokio::test]
    async fn git_ignores_the_folder_of_a_project_below_a_linked_worktree() {
        let root = crate::shared::test_dir("exclude-linked");
        let repo = root.join("repo");
        fs::create_dir(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&repo, &["worktree", "add", "-q", "../linked"]);
        let project = root.join("linked").join("apps [web]");
        fs::create_dir(&project).unwrap();
        assert_eq!(add(&project, &project, IMAGES).await.unwrap(), Exclusion::Listed);
        git(&project, &["check-ignore", "-q", ".codenomad/design/a.png"]);
        fs::remove_dir_all(root).unwrap();
    }

    #[tokio::test]
    async fn outside_git_and_a_refused_write_are_told_apart() {
        let dir = crate::shared::test_dir("exclude-refused");
        assert_eq!(add(&dir, &dir, IMAGES).await.unwrap(), Exclusion::NotRepository);
        git(&dir, &["init", "-q"]);
        let file = dir.join(".git/info/exclude");
        let writable = fs::metadata(&file).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&file, read_only).unwrap();
        assert!(add(&dir, &dir, IMAGES).await.is_err());
        fs::set_permissions(&file, writable).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }
}
