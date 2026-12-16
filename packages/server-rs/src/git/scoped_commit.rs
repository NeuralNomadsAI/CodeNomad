//! Publish a captured index tree against an exact Git ref.
use super::{Output, TWO_MIB, bad, coded, conflict, index_lock::IndexLock, run, sha, user_command};
use crate::Error;
use axum::http::StatusCode as Status;
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
};

pub(super) fn head_changed() -> Error {
    coded(Status::CONFLICT, "HEAD changed", "git_head_changed")
}

fn object(output: Output) -> Result<String, Error> {
    let oid = output.text().trim().to_owned();
    output.mutation()?;
    if sha(&oid) { Ok(oid) } else { Err(bad("Invalid Git object ID")) }
}

async fn reference(dir: &Path) -> Result<String, Error> {
    let out = user_command::run(dir, &["symbolic-ref", "--quiet", "HEAD"]).await?;
    if out.code == 1 {
        return Ok("HEAD".to_owned());
    }
    let reference = out.ok()?.text().trim_end_matches(['\r', '\n']).to_owned();
    if reference.starts_with("refs/") && !reference.chars().any(char::is_control) {
        Ok(reference)
    } else {
        Err(bad("Invalid Git HEAD reference"))
    }
}

pub(super) async fn head(dir: &Path, reference: &str) -> Result<Option<String>, Error> {
    let out = user_command::run(dir, &["rev-parse", "--verify", "--quiet", reference]).await?;
    if out.code == 1 && out.err.is_empty() { Ok(None) } else { object(out).map(Some) }
}

pub(super) async fn checked_tree(
    dir: &Path,
    prefix: Option<&Path>,
    base: &str,
    amend: bool,
    index: &IndexLock,
) -> Result<String, Error> {
    // write-tree may refresh the cache tree. Keep that write private while
    // the checkout index is locked through signing and ref publication.
    let mut command = user_command::literal_command(dir, &["write-tree"]);
    command.env("GIT_INDEX_FILE", &index.path);
    let tree = object(user_command::execute(command).await?)?;
    let Some(prefix) = prefix else { return Ok(tree) };
    let changed = run(
        dir,
        &[
            "diff-tree",
            "-r",
            "--no-commit-id",
            "--no-relative",
            "--no-renames",
            "--name-only",
            "-z",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=none",
            base,
            &tree,
            "--",
        ],
        TWO_MIB,
    )
    .await?
    .ok()?;
    if changed.bytes.is_empty() && !amend {
        return Err(bad("No staged changes to commit"));
    }
    if super::path_text(changed.bytes)?.split_terminator('\0').any(|path| !Path::new(path).starts_with(prefix)) {
        return Err(conflict(
            "Staged changes are outside the opened folder. Open the checkout root to review and commit them.",
        ));
    }
    Ok(tree)
}

pub(super) async fn publish(
    dir: &Path,
    target: &str,
    old: &str,
    new: &str,
    amend: bool,
    _index: IndexLock,
) -> Result<(), Error> {
    // A no-deref update to HEAD could detach a branch checked out after the ref check.
    if amend && !target.starts_with("refs/heads/") {
        return Err(bad("Replace requires a checked-out branch"));
    }
    if reference(dir).await? != target {
        return Err(head_changed());
    }
    let message = if amend { "commit (amend)" } else { "commit" };
    let args = ["update-ref", "--no-deref", "-m", message, target, new, old];
    let command = if amend { user_command::literal_command(dir, &args) } else { user_command::command(dir, &args) };
    let result = user_command::execute(command).await?;
    if result.code != 0
        && head(dir, target)
            .await?
            .as_deref()
            .map_or_else(|| old.bytes().any(|byte| byte != b'0'), |current| current != old)
    {
        return Err(head_changed());
    }
    result.mutation()
}

struct MessageFile(PathBuf);
impl Drop for MessageFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

async fn hook(dir: &Path, name: &str, args: &[&str]) -> Result<(), Error> {
    let mut command = vec!["hook", "run", "--ignore-missing", name, "--"];
    command.extend(args);
    user_command::run(dir, &command).await?.mutation()
}

pub(super) async fn commit(
    dir: &Path,
    prefix: Option<&Path>,
    data: &Path,
    message: &str,
    expected: Option<(&str, &str)>,
) -> Result<String, Error> {
    let amend = expected.is_some();
    let target = reference(dir).await?;
    let previous = head(dir, &target).await?;
    if let Some((head, reference)) = expected {
        if !reference.starts_with("refs/heads/") {
            return Err(bad("Replace requires a checked-out branch"));
        }
        if target != reference || previous.as_deref() != Some(head) {
            return Err(head_changed());
        }
    }
    let operation = user_command::run(
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "MERGE_HEAD",
            "--git-path",
            "CHERRY_PICK_HEAD",
            "--git-path",
            "REVERT_HEAD",
            "--git-path",
            "rebase-merge",
            "--git-path",
            "rebase-apply",
        ],
    )
    .await?
    .ok()?
    .text();
    if operation.lines().any(|path| Path::new(path).exists()) {
        return Err(conflict(if prefix.is_some() {
            "Open the checkout root to finish the in-progress Git operation"
        } else {
            "Finish the in-progress Git operation before replacing the commit"
        }));
    }

    let base = match &previous {
        Some(oid) => oid.clone(),
        None => object(
            user_command::execute_with_stdin(
                user_command::command(dir, &["hash-object", "-t", "tree", "-w", "--stdin"]),
                Vec::new(),
            )
            .await?,
        )?,
    };
    let bytes = if amend { format!("{message}\n").into_bytes() } else { hooked_message(dir, data, message).await? };
    let index = IndexLock::snapshot(dir).await?;
    let tree = checked_tree(dir, prefix, &base, amend, &index).await?;
    #[cfg(test)]
    super::p95_tests::pause_after_snapshot(dir).await;
    let signing = user_command::run(dir, &["config", "--type=bool", "--get", "commit.gpgSign"]).await?;
    let sign = if signing.code == 1 { false } else { signing.ok()?.text().trim() == "true" };
    let mut args = vec!["commit-tree", &tree, "-F", "-"];
    if sign {
        args.push("-S");
    }
    let original =
        if amend { run(dir, &["cat-file", "commit", &base], TWO_MIB).await?.ok()?.bytes } else { Vec::new() };
    let headers = original.split(|byte| *byte == b'\n').take_while(|line| !line.is_empty());
    if amend
        && headers.clone().any(|line| {
            ![b"tree ".as_slice(), b"parent ", b"author ", b"committer "].iter().any(|prefix| line.starts_with(prefix))
        })
    {
        return Err(conflict("Cannot replace a commit with unsupported Git headers, such as a merge tag or signature"));
    }
    let parents = if amend {
        headers
            .clone()
            .filter_map(|line| line.strip_prefix(b"parent "))
            .map(std::str::from_utf8)
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| bad("Invalid Git parent ID"))?
    } else {
        previous.as_deref().into_iter().collect()
    };
    if amend && !parents.is_empty() {
        let visible = run(dir, &["rev-list", "--max-count=1", "--parents", &base, "--"], TWO_MIB).await?.ok()?.text();
        if visible.split_ascii_whitespace().nth(1).is_none() {
            return Err(conflict("Cannot replace a shallow boundary commit. Fetch more history first."));
        }
    }
    for parent in parents {
        if !sha(parent) {
            return Err(bad("Invalid Git parent ID"));
        }
        args.extend(["-p", parent]);
    }
    let mut command = user_command::command(dir, &args);
    if amend {
        let author = headers
            .clone()
            .find_map(|line| line.strip_prefix(b"author "))
            .and_then(|line| std::str::from_utf8(line).ok())
            .ok_or_else(|| bad("Invalid Git author"))?;
        let (identity, date) = author.rsplit_once("> ").ok_or_else(|| bad("Invalid Git author"))?;
        let (name, email) = identity.rsplit_once(" <").ok_or_else(|| bad("Invalid Git author"))?;
        command.env("GIT_AUTHOR_NAME", name).env("GIT_AUTHOR_EMAIL", email).env("GIT_AUTHOR_DATE", format!("@{date}"));
    }
    let new = object(user_command::execute_with_stdin(command, bytes).await?)?;
    let old = previous.unwrap_or_else(|| "0".repeat(new.len()));
    publish(dir, &target, &old, &new, amend, index).await?;
    if !amend {
        let _ = hook(dir, "post-commit", &[]).await;
    }
    Ok(new)
}

async fn hooked_message(dir: &Path, data: &Path, message: &str) -> Result<Vec<u8>, Error> {
    // Ordinary commits retain their hooks; they may edit the index before the snapshot.
    hook(dir, "pre-commit", &[]).await?;
    let path = MessageFile(data.join(format!("git-commit-message-{}", uuid::Uuid::new_v4())));
    writeln!(std::fs::File::create_new(&path.0).map_err(|_| bad("Cannot prepare the commit message"))?, "{message}")
        .map_err(|_| bad("Cannot prepare the commit message"))?;
    let file = path.0.to_str().ok_or_else(|| bad("Invalid commit message path"))?;
    hook(dir, "prepare-commit-msg", &[file, "message"]).await?;
    hook(dir, "commit-msg", &[file]).await?;
    let mut bytes = Vec::new();
    std::fs::File::open(&path.0)
        .and_then(|file| file.take(16386).read_to_end(&mut bytes))
        .map_err(|_| bad("Cannot read the prepared commit message"))?;
    if bytes.len() > 16385 || bytes.contains(&0) || bytes.iter().all(u8::is_ascii_whitespace) {
        return Err(bad("Invalid commit message"));
    }
    Ok(bytes)
}
