use std::{collections::BTreeMap, io::Read, path::Path, time::Duration};

use serde_json::{Value, json};

use super::{Kind, MAX_NUMBER, Provider, Repository, Target, repository_source};
use crate::{Error, git};

const KEY: &str = "codenomad-work-item";
const LINKS_LIMIT: usize = 200;
const OUTPUT_BYTES: usize = 4 * 1024 * 1024;

pub(super) fn branch(kind: Kind, number: u64) -> String {
    format!("{}-{number}", if kind == Kind::Issue { "issue" } else { "pr" })
}

fn parse_link<'a>(repository: &str, name: &str, value: &'a str) -> Option<(Kind, u64, &'a str)> {
    let (source, item) = value.split_once('#')?;
    let (item, branch_point) = item.split_once('@')?;
    let (kind, number) = item.split_once('/')?;
    let (start, claimed_name) = branch_point.split_once('/')?;
    let kind = match kind {
        "issue" => Kind::Issue,
        "pullrequest" => Kind::PullRequest,
        _ => return None,
    };
    let number = number.parse::<u64>().ok().filter(|n| (1..=MAX_NUMBER).contains(n))?;
    (source == repository && claimed_name == name && name == branch(kind, number) && git::sha(start))
        .then_some((kind, number, start))
}

fn branch_conflict() -> Error {
    git::conflict("Another branch already holds the work item branch name")
}

fn kind_key(kind: Kind) -> &'static str {
    if kind == Kind::Issue { "issue" } else { "pullrequest" }
}

fn marker(target: &Target) -> String {
    format!("codenomad: work item {}/{}", kind_key(target.kind), target.number)
}

async fn repository(checkout: &Path, target: &Target) -> Result<Repository, Error> {
    let repo = repository_source::resolve(checkout).await.map_err(git::bad)?;
    if target.repository != format!("{}/{}", repo.host, repo.repository) {
        return Err(git::conflict("The selected repository changed"));
    }
    Ok(repo)
}

async fn hash(checkout: &Path, reference: &str) -> Result<String, Error> {
    let revision =
        git::run(checkout, &["rev-parse", "--verify", &format!("{reference}^{{commit}}")], 1024).await?.ok()?.text();
    let revision = revision.trim();
    if !git::sha(revision) {
        return Err(git::conflict("The starting commit is unavailable"));
    }
    Ok(revision.to_owned())
}

/// Git stores the previous object ID in the files-backend reflog, but omits it from `reflog show`.
async fn starts_at_creation(checkout: &Path, reference: &str) -> Result<bool, Error> {
    let paths =
        git::run(checkout, &["rev-parse", "--path-format=absolute", "--git-common-dir"], 16 * 1024).await?.ok()?.text();
    let root = dunce::canonicalize(paths.trim()).map_err(|_| branch_conflict())?;
    let file = root.join("logs").join(reference);
    tokio::task::spawn_blocking(move || {
        match dunce::canonicalize(&file) {
            Ok(actual) if actual == file => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            _ => return Err(branch_conflict()),
        }
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
        }
        let file = options.open(file).map_err(|_| branch_conflict())?;
        if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
            return Err(branch_conflict());
        }
        let mut bytes = Vec::new();
        file.take(65).read_to_end(&mut bytes).map_err(|_| branch_conflict())?;
        let Some(at) = bytes.iter().position(|byte| *byte == b' ') else { return Ok(false) };
        Ok(matches!(at, 40 | 64) && bytes[..at].iter().all(|byte| *byte == b'0'))
    })
    .await
    .map_err(|_| branch_conflict())?
}

pub(super) async fn revision(checkout: &Path, target: &Target) -> Result<Option<String>, Error> {
    repository(checkout, target).await?;
    let name = target.branch();
    let reference = format!("refs/heads/{name}");
    let refs = git::run(checkout, &["for-each-ref", "--format=%(refname:strip=2)", "refs/heads/"], OUTPUT_BYTES)
        .await?
        .ok()?
        .text();
    if refs.lines().any(|other| other != name && other.eq_ignore_ascii_case(&name)) {
        return Err(branch_conflict());
    }
    if !refs.lines().any(|other| other == name) {
        return Ok(None);
    }
    let key = format!("branch.{name}.{KEY}");
    let stored = git::run(checkout, &["config", "--local", "--null", "--get-all", &key], 4096).await?.text();
    let (kind, number, start) = stored
        .strip_suffix('\0')
        .filter(|value| !value.contains('\0'))
        .and_then(|value| parse_link(&target.repository, &name, value))
        .ok_or_else(branch_conflict)?;
    if kind != target.kind || number != target.number {
        return Err(branch_conflict());
    }
    let mut history =
        git::run(checkout, &["reflog", "show", "--format=%gs", &reference, "--"], OUTPUT_BYTES).await?.ok()?.text();
    history.make_ascii_lowercase();
    let first = history.lines().last().unwrap_or("");
    let ours = first == marker(target);
    let renamed =
        history.lines().any(|line| line.starts_with("branch: copied ") || line.starts_with("branch: renamed "));
    if renamed || (!ours && (first.starts_with("branch: created ") || starts_at_creation(checkout, &reference).await?))
    {
        return Err(branch_conflict());
    }
    if !ours && git::run(checkout, &["merge-base", "--is-ancestor", start, &reference], 1024).await?.code != 0 {
        return Err(branch_conflict());
    }
    Ok(Some(hash(checkout, &reference).await?))
}

async fn fetch_pr_head(checkout: &Path, repo: &Repository, number: u64) -> Result<String, Error> {
    let source = if repo.provider == Provider::GitLab {
        format!("refs/merge-requests/{number}/head")
    } else {
        format!("refs/pull/{number}/head")
    };
    let scratch = format!("refs/codenomad/fetch/{}", uuid::Uuid::new_v4());
    let mut command = git::command(
        checkout,
        &[
            "fetch",
            "--no-tags",
            "--no-prune",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--refmap=",
            "--",
            &repo.remote,
            &format!("{source}:{scratch}"),
        ],
    );
    command.env("GCM_INTERACTIVE", "never");
    if !crate::bench::isolated_opencode() {
        for key in ["GIT_SSH", "GIT_SSH_COMMAND"] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
    }
    let fetched = tokio::time::timeout(Duration::from_secs(30), git::user_command::execute(command)).await;
    let result = match fetched {
        Ok(Ok(reply)) if reply.code == 0 => hash(checkout, &scratch).await,
        _ => Err(git::conflict("Unable to fetch the pull request head")),
    };
    git::run(checkout, &["update-ref", "-d", &scratch], 1024).await?.ok()?;
    result
}

pub(super) async fn ensure<F: Future<Output = Result<(), Error>> + Send>(
    checkout: &Path,
    target: &Target,
    admit: impl Fn() -> F + Send + Sync,
) -> Result<String, Error> {
    let common =
        git::run(checkout, &["rev-parse", "--path-format=absolute", "--git-common-dir"], 16 * 1024).await?.ok()?.text();
    let identity = crate::worktrees::fence::identity(Path::new(common.trim()));
    let _locked = crate::worktrees::fence::serialize(format!("work item branch\n{identity}")).await;
    admit().await?;
    if let Some(revision) = revision(checkout, target).await? {
        return Ok(revision);
    }
    let repo = repository(checkout, target).await?;
    let start = match target.kind {
        Kind::Issue => hash(checkout, "HEAD").await?,
        Kind::PullRequest => fetch_pr_head(checkout, &repo, target.number).await?,
    };
    if repository(checkout, target).await?.remote != repo.remote || revision(checkout, target).await?.is_some() {
        return Err(git::conflict("The selected repository or branch changed"));
    }
    admit().await?;
    let name = target.branch();
    let reference = format!("refs/heads/{name}");
    git::run(checkout, &["update-ref", "--create-reflog", "-m", &marker(target), &reference, &start, ""], 1024)
        .await?
        .ok()
        .map_err(|_| branch_conflict())?;
    let key = format!("branch.{name}.{KEY}");
    let value = format!("{}#{}/{}@{start}/{name}", target.repository, kind_key(target.kind), target.number);
    let written = git::run(checkout, &["config", "--local", "--replace-all", &key, &value], 1024).await;
    if !written.is_ok_and(|reply| reply.code == 0) {
        // A checkout or branch settings may already have adopted the new ref.
        let held = git::run(checkout, &["for-each-ref", "--format=%(worktreepath)", &reference], 16 * 1024).await;
        let settings =
            git::run(checkout, &["config", "--local", "--get-regexp", &format!(r"^branch\.{name}\.")], 16 * 1024).await;
        if held.is_ok_and(|answer| answer.code == 0 && answer.text().trim().is_empty())
            && settings.is_ok_and(|answer| answer.code == 1)
        {
            let _ = git::run(checkout, &["update-ref", "-d", &reference, &start], 1024).await;
        }
        return Err(git::conflict("Unable to record the work item branch"));
    }
    Ok(start)
}

pub(super) async fn list(checkout: &Path) -> Result<(String, Vec<Value>), Error> {
    let repo = repository_source::resolve(checkout).await.map_err(git::bad)?;
    let identity = format!("{}/{}", repo.host, repo.repository);
    let key_ending = format!(".{KEY}");
    let config = git::run(
        checkout,
        &["config", "--local", "--null", "--get-regexp", r"^branch\..*\.codenomad-work-item$"],
        OUTPUT_BYTES,
    )
    .await?;
    if config.code == 1 {
        return Ok((identity, Vec::new()));
    }
    let config = config.ok()?.text();
    let refs = git::run(checkout, &["for-each-ref", "--format=%(refname:strip=2)", "refs/heads/"], OUTPUT_BYTES)
        .await?
        .ok()?
        .text();
    let mut branches = BTreeMap::new();
    for (key, value) in config.split_terminator('\0').filter_map(|line| line.split_once('\n')) {
        if let Some(name) = key.strip_prefix("branch.").and_then(|key| key.strip_suffix(&key_ending)) {
            branches.entry(name).and_modify(|stored| *stored = None).or_insert(Some(value));
        }
    }
    let links = refs
        .lines()
        .filter_map(|name| {
            let (kind, number, _) = parse_link(&identity, name, branches.get(name)?.as_ref()?)?;
            Some(json!({"kind":kind,"number":number,"branch":name}))
        })
        .take(LINKS_LIMIT)
        .collect();
    Ok((identity, links))
}

#[test]
fn links_are_bound_to_their_repository_item_and_original_branch_name() {
    let repo = "github.com/team/project";
    let start = "3a38b65dc006740892d27e9909f5a1a6609cf6da";
    let value = format!("{repo}#pullrequest/23@{start}/pr-23");
    assert!(matches!(parse_link(repo, "pr-23", &value), Some((Kind::PullRequest, 23, _))));
    assert!(parse_link("github.com/team/fork", "pr-23", &value).is_none());
    assert!(parse_link(repo, "copied", &value).is_none());
    assert!(parse_link(repo, "issue-23", &value).is_none());
}
