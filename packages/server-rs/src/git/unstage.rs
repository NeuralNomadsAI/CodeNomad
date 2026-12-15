//! Restore only selected index entries, even if a path becomes a directory.
use super::{TWO_MIB, bad, index_lock::IndexLock, path_text, run, stage_scope, user_command};
use crate::Error;
use std::path::Path;
use tokio::process::Command;

#[cfg(test)]
tokio::task_local! {
    pub(super) static BEFORE_PUBLISH: std::sync::Arc<crate::worktrees::fence_test_trace::Pause>;
}

pub(super) async fn restore(
    dir: &Path,
    paths: &[String],
    verify_live: impl Fn() -> Result<(), Error>,
    configure: impl Fn(&mut Command),
) -> Result<(), Error> {
    let revision = head(dir).await?;
    let batches = match &revision {
        Some((prefix, hash)) => batches(dir, paths, prefix, hash).await?,
        None => Vec::new(),
    };
    verify_live()?;
    let lock = IndexLock::snapshot(dir).await?;
    let command = |args: &[&str]| {
        let mut cmd = user_command::literal_command(dir, args);
        configure(&mut cmd);
        cmd.env("GIT_INDEX_FILE", &lock.path);
        cmd
    };
    if revision.is_none() {
        // Preserve Git's protection of staged-only content on an unborn branch.
        let cmd = command(&["rm", "--cached", "--quiet", "--pathspec-from-file=-", "--pathspec-file-nul"]);
        let mut input = paths.join("\0").into_bytes();
        input.push(0);
        user_command::execute_with_stdin(cmd, input).await?.mutation()?;
    } else {
        for batch in batches {
            let mut cmd = command(&["update-index", "--add", "--force-remove", "--force-write-index"]);
            cmd.args(batch);
            user_command::execute(cmd).await?.mutation()?;
        }
    }
    // A concurrent commit can have completed while preparing the selection.
    // Check the source again while holding index.lock, before publishing it.
    if head(dir).await? != revision {
        return Err(super::scoped_commit::head_changed());
    }
    #[cfg(test)]
    if let Ok(pause) = BEFORE_PUBLISH.try_with(std::sync::Arc::clone) {
        pause.reached.add_permits(1);
        pause.release.acquire().await.unwrap().forget();
    }
    verify_live()?;
    lock.publish()
}

async fn head(dir: &Path) -> Result<Option<(String, String)>, Error> {
    let args = ["rev-parse", "--show-prefix", "--verify", "--quiet", "HEAD"];
    let out = run(dir, &args, 32768).await?;
    if out.code == 1 && out.err.is_empty() {
        return Ok(None);
    }
    let output = path_text(out.ok()?.bytes)?;
    let (prefix, hash) = output.trim_end().rsplit_once('\n').ok_or_else(|| bad("Git read failed"))?;
    if !super::sha(hash) {
        return Err(bad("Git read failed"));
    }
    Ok(Some((prefix.to_owned(), hash.to_owned())))
}

async fn batches(dir: &Path, paths: &[String], prefix: &str, head: &str) -> Result<Vec<Vec<String>>, Error> {
    // --index-info implicitly enables --replace, which can evict an unselected
    // ancestor or descendant. --cacheinfo refuses that collision under Git's lock.
    let entries = stage_scope::head_entries(dir, paths, head).await?;
    let mut batches = vec![Vec::new()];
    let mut bytes = 0;
    let mut total = 0;
    let mut push = |option: Option<&str>, value: String| -> Result<(), Error> {
        let cost = value.len() + 16;
        total += cost;
        if cost > 12000 || total > 4 * TWO_MIB {
            return Err(bad("Invalid path count"));
        }
        if bytes + cost > 12000 {
            batches.push(Vec::new());
            bytes = 0;
        }
        bytes += cost;
        let batch = batches.last_mut().unwrap();
        if let Some(option) = option {
            batch.push(option.to_owned());
        }
        batch.push(value);
        Ok(())
    };
    // Remove both ends first: neither rename direction depends on request order.
    for path in paths {
        push(None, format!("./{path}"))?;
    }
    for (path, object) in entries {
        // --cacheinfo paths are always relative to the repository root.
        push(Some("--cacheinfo"), format!("{object},{prefix}{path}"))?;
    }
    Ok(batches)
}
