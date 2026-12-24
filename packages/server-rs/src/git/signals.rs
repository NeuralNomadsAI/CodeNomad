//! What the conditions of a Mission calendar show: files, branches and forge activity since the last look.
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    repository_source::{Provider, Repository},
    work_items::transport,
};

const TIMEOUT: Duration = Duration::from_secs(30);
const FILES_BYTES: u64 = 4 * 1024 * 1024;
const PAGE: usize = 50;
const PAGES: usize = 4;

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum Condition {
    FilesChanged {
        paths: Vec<String>,
    },
    BranchCommits {
        r#ref: String,
        directory: Option<String>,
    },
    RemoteBranchCommits {
        provider: Provider,
        host: String,
        repository: String,
        r#ref: String,
    },
    RepositoryActivity {
        provider: Provider,
        host: String,
        repository: String,
        event: Option<Event>,
        activity: Option<Activity>,
        author: Option<String>,
    },
    GithubIssue {
        repository: String,
        author: Option<String>,
    },
    GithubPullRequest {
        repository: String,
        author: Option<String>,
    },
    GithubSecurityAlert {
        repository: String,
    },
    GithubNotification {
        repository: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Event {
    IssueCreated,
    PullRequestOpened,
    PullRequestMerged,
}

/// Anything that happens to them, instead of one event.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Activity {
    Issues,
    PullRequests,
    Releases,
    All,
}

/// What a condition shows now, to compare with next time.
#[derive(Debug, PartialEq)]
pub(crate) struct Shown {
    pub seen: Value,
    /// What changed since the last look. The first look only sets the starting point.
    pub event: Option<String>,
}

pub(crate) fn check(condition: &Value) -> Result<(), String> {
    parse(condition).map(drop)
}

fn parse(condition: &Value) -> Result<Condition, String> {
    let parsed = Condition::deserialize(condition).map_err(|err| format!("Invalid launch condition: {err}"))?;
    let (repository, host, branch) = match &parsed {
        Condition::FilesChanged { paths } => {
            if paths.is_empty() || !paths.iter().all(|path| relative(path)) {
                return Err("Invalid launch condition: file paths".into());
            }
            (None, None, None)
        }
        Condition::BranchCommits { r#ref, .. } => (None, None, Some(r#ref)),
        Condition::RemoteBranchCommits { repository, host, r#ref, .. } => (Some(repository), Some(host), Some(r#ref)),
        Condition::RepositoryActivity { event, activity, .. } if event.is_some() == activity.is_some() => {
            return Err("Invalid launch condition: event".into());
        }
        Condition::RepositoryActivity { repository, host, .. } => (Some(repository), Some(host), None),
        Condition::GithubIssue { repository, .. }
        | Condition::GithubPullRequest { repository, .. }
        | Condition::GithubSecurityAlert { repository } => (Some(repository), None, None),
        Condition::GithubNotification { repository } => (repository.as_ref(), None, None),
    };
    let segment = |part: &str| {
        !matches!(part, "" | "." | "..")
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    };
    if repository.is_some_and(|path| !path.contains('/') || !path.split('/').all(segment)) {
        return Err("Invalid launch condition: repository".into());
    }
    let host_ok = |host: &String| {
        !host.starts_with('-') && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'))
    };
    if host.is_some_and(|host| host.is_empty() || !host_ok(host)) {
        return Err("Invalid launch condition: host".into());
    }
    let ref_ok = |name: &String| {
        !name.is_empty() && !name.starts_with('-') && !name.chars().any(|c| c.is_whitespace() || c.is_control())
    };
    if branch.is_some_and(|name| !ref_ok(name)) {
        return Err("Invalid launch condition: branch".into());
    }
    Ok(parsed)
}

/// `directory` is a checkout of the project; `before` is what the last look returned.
pub(crate) async fn look(directory: &Path, condition: &Value, before: Option<&Value>) -> Result<Shown, String> {
    let condition = parse(condition)?;
    let look = async {
        match condition {
            Condition::FilesChanged { paths } => {
                let (root, listed) = (directory.to_owned(), paths.join(", "));
                let seen = tokio::task::spawn_blocking(move || fingerprint(&root, &paths))
                    .await
                    .map_err(|_| "The files could not be read".to_owned())??;
                Ok(compared(json!(seen), before, format!("files changed ({listed})")))
            }
            Condition::BranchCommits { r#ref, directory: inside } => {
                // Every checkout of the project shows the same branches: only a nested repository has another folder.
                let inside = inside.filter(|path| !Path::new(path).is_absolute());
                let place = match &inside {
                    Some(path) if relative(path) => nested(directory, path)?,
                    Some(path) => return Err(format!("Invalid folder {path}")),
                    None => directory.to_owned(),
                };
                let args = ["rev-parse", "--verify", "--end-of-options", r#ref.as_str()];
                let read = super::run(&place, &args, 4096).await.and_then(super::Output::ok);
                let commit = read.map_err(|_| format!("Branch {} could not be read", r#ref))?.text();
                Ok(compared(json!(commit.trim()), before, format!("new commits on {}", r#ref)))
            }
            Condition::RemoteBranchCommits { provider, host, repository, r#ref } => {
                let name = r#ref.strip_prefix("refs/heads/").unwrap_or(&r#ref);
                let encoded = encode(name);
                let route = match provider {
                    Provider::GitLab => format!("projects/{}/repository/branches/{encoded}", encode(&repository)),
                    _ => format!("repos/{repository}/branches/{encoded}"),
                };
                let event = format!("new commits on {name} in {repository}");
                let reply = request(&forge(provider, host, repository), &route).await?;
                let commit = &reply.1["commit"];
                let commit = commit["sha"].as_str().or(commit["id"].as_str());
                let commit = commit.ok_or("The forge did not name the commit of the branch")?;
                Ok(compared(json!(commit), before, event))
            }
            Condition::RepositoryActivity { provider, host, repository, event: Some(event), author, .. } => {
                let feed = Feed::events(provider, &repository, event, author);
                activity(&forge(provider, host, repository), feed, before).await
            }
            Condition::RepositoryActivity { provider, host, repository, activity: watched, author, .. } => {
                let all = [Activity::Issues, Activity::PullRequests, Activity::Releases];
                let kinds = all.into_iter().filter(|kind| watched == Some(Activity::All) || watched == Some(*kind));
                let feeds: Vec<_> =
                    kinds.map(|kind| Feed::activity(provider, &repository, kind, author.clone())).collect();
                let repo = forge(provider, host, repository);
                let (mut seen, mut events) = (vec![], vec![]);
                for (index, feed) in feeds.into_iter().enumerate() {
                    let shown = activity(&repo, feed, before.and_then(|before| before.get(index))).await?;
                    seen.push(shown.seen);
                    events.extend(shown.event);
                }
                Ok(Shown { seen: json!(seen), event: (!events.is_empty()).then(|| events.join("; ")) })
            }
            Condition::GithubIssue { repository, author } => {
                let route = format!("repos/{repository}/issues?state=all&sort=updated&direction=desc");
                let feed = Feed { issues: Some(true), author, ..Feed::new("issue activity", route) };
                activity(&forge(Provider::GitHub, "github.com".into(), repository), feed, before).await
            }
            Condition::GithubPullRequest { repository, author } => {
                let route = format!("repos/{repository}/pulls?state=all&sort=updated&direction=desc");
                let feed = Feed { author, ..Feed::new("pull request activity", route) };
                activity(&forge(Provider::GitHub, "github.com".into(), repository), feed, before).await
            }
            Condition::GithubSecurityAlert { repository } => {
                let route = format!("repos/{repository}/dependabot/alerts?sort=updated&direction=desc");
                let feed = Feed { paged: false, ..Feed::new("security alerts", route) };
                activity(&forge(Provider::GitHub, "github.com".into(), repository), feed, before).await
            }
            Condition::GithubNotification { repository } => {
                let scope = repository.as_ref().map(|path| format!("repos/{path}/")).unwrap_or_default();
                let feed = Feed::new("notifications", format!("{scope}notifications?all=true"));
                let repository = repository.unwrap_or_default();
                activity(&forge(Provider::GitHub, "github.com".into(), repository), feed, before).await
            }
        }
    };
    tokio::time::timeout(TIMEOUT, look).await.unwrap_or_else(|_| Err("No answer in time".into()))
}

fn compared(seen: Value, before: Option<&Value>, event: String) -> Shown {
    let changed = before.is_some_and(|before| *before != seen);
    Shown { seen, event: changed.then_some(event) }
}

fn relative(path: &str) -> bool {
    !path.contains(['\\', ':'])
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// A path below `root`, unless a link on the way leads elsewhere.
fn nested(root: &Path, path: &str) -> Result<PathBuf, String> {
    let mut place = root.to_owned();
    for part in path.split('/') {
        place.push(part);
        match std::fs::symlink_metadata(&place) {
            Ok(meta) if meta.file_type().is_symlink() => return Err(format!("{path} goes through a link")),
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(format!("{path}: {err}")),
        }
    }
    Ok(place)
}

fn fingerprint(root: &Path, paths: &[String]) -> Result<String, String> {
    std::fs::read_dir(root).map_err(|err| format!("The project folder could not be read: {err}"))?;
    let mut hash = Sha256::new();
    let mut total = 0;
    for path in paths.iter().collect::<BTreeSet<_>>() {
        hash.update(path.as_bytes());
        let place = nested(root, path)?;
        match std::fs::metadata(&place) {
            Ok(meta) if meta.is_file() => {
                total += meta.len();
                if total > FILES_BYTES {
                    return Err("The watched files are too large".into());
                }
                let bytes = std::fs::read(&place).map_err(|err| format!("{path}: {err}"))?;
                hash.update([1]);
                hash.update(Sha256::digest(bytes));
            }
            Ok(_) => return Err(format!("{path} is not a file")),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => hash.update([0]),
            Err(err) => return Err(format!("{path}: {err}")),
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

fn encode(text: &str) -> String {
    percent_encoding::utf8_percent_encode(text, percent_encoding::NON_ALPHANUMERIC).to_string()
}

fn forge(provider: Provider, host: String, repository: String) -> Repository {
    Repository { provider, host: host.to_ascii_lowercase(), repository, remote: String::new(), tea_login: None }
}

/// The server's clock, in milliseconds, and the answer.
async fn request(repo: &Repository, route: &str) -> Result<(Option<i64>, Value), String> {
    let reply = transport::read(repo, route).await.map_err(|why| match why {
        "sign_in" => format!("Sign in to {} to read it", repo.host),
        _ => format!("{} is unavailable", repo.host),
    })?;
    if reply.status != 200 {
        return Err(format!("{} answered {}", repo.host, reply.status));
    }
    let date = reply.headers.get("date").and_then(|date| date.to_str().ok());
    let date = date.and_then(|date| jiff::fmt::rfc2822::DateTimeParser::new().parse_timestamp(date).ok());
    let body = serde_json::from_slice(&reply.body).map_err(|_| format!("{} sent an unreadable answer", repo.host))?;
    Ok((date.map(|date| date.as_millisecond()), body))
}

/// A list of the forge, the most recent first.
struct Feed {
    name: &'static str,
    route: String,
    /// The field the list is sorted by, if the forge sorts it: nothing older than the last look needs reading.
    order: Option<&'static str>,
    /// The field that dates the event itself.
    at: &'static str,
    /// Keep only the issues, or only the pull requests, of a list that mixes them.
    issues: Option<bool>,
    author: Option<String>,
    paged: bool,
    /// One page always holds what is new.
    short: bool,
    size: &'static str,
}

impl Feed {
    fn new(name: &'static str, route: String) -> Self {
        let (order, at) = (Some("updated_at"), "updated_at");
        Self { name, route, order, at, issues: None, author: None, paged: true, short: false, size: "per_page" }
    }

    fn events(provider: Provider, repository: &str, event: Event, author: Option<String>) -> Self {
        let (name, at) = match event {
            Event::IssueCreated => ("issues created", "created_at"),
            Event::PullRequestOpened => ("pull requests opened", "created_at"),
            Event::PullRequestMerged => ("pull requests merged", "merged_at"),
        };
        let issue = event == Event::IssueCreated;
        let merged = event == Event::PullRequestMerged;
        let order = if merged { "updated_at" } else { "created_at" };
        let (route, order, size) = match provider {
            Provider::GitHub => {
                let list = if issue { "issues" } else { "pulls" };
                let state = if merged { "closed" } else { "all" };
                let sort = if merged { "updated" } else { "created" };
                let route = format!("repos/{repository}/{list}?state={state}&sort={sort}&direction=desc");
                (route, Some(order), "per_page")
            }
            Provider::GitLab => {
                let list = if issue { "issues" } else { "merge_requests" };
                let state = if merged { "merged" } else { "all" };
                let project = encode(repository);
                let route = format!("projects/{project}/{list}?scope=all&state={state}&order_by={order}&sort=desc");
                (route, Some(order), "per_page")
            }
            Provider::Gitea if issue => (format!("repos/{repository}/issues?type=issues&state=all"), None, "limit"),
            Provider::Gitea => {
                (format!("repos/{repository}/pulls?state=all&sort=recentupdate"), Some("updated_at"), "limit")
            }
        };
        let issues = (issue && provider == Provider::GitHub).then_some(true);
        Self { name, route, order, at, issues, author, paged: true, short: false, size }
    }

    fn activity(provider: Provider, repository: &str, kind: Activity, author: Option<String>) -> Self {
        let project = match provider {
            Provider::GitLab => format!("projects/{}", encode(repository)),
            _ => format!("repos/{repository}"),
        };
        let size = if provider == Provider::Gitea { "limit" } else { "per_page" };
        // Its creation dates from the commit, so only its publication tells that a release is new.
        if kind == Activity::Releases {
            let at = if provider == Provider::GitLab { "released_at" } else { "published_at" };
            let route = format!("{project}/releases?");
            return Self { order: None, at, author, short: true, size, ..Self::new("releases", route) };
        }
        let issue = kind == Activity::Issues;
        let (name, list) = match (issue, provider) {
            (true, _) => ("issue activity", "issues"),
            (false, Provider::GitLab) => ("merge request activity", "merge_requests"),
            (false, _) => ("pull request activity", "pulls"),
        };
        let sort = match provider {
            Provider::GitHub => "&sort=updated&direction=desc",
            Provider::GitLab => "&scope=all&order_by=updated_at&sort=desc",
            Provider::Gitea if issue => "&type=issues",
            Provider::Gitea => "&sort=recentupdate",
        };
        let order = (provider != Provider::Gitea || !issue).then_some("updated_at");
        let issues = (issue && provider == Provider::GitHub).then_some(true);
        Self { order, issues, author, size, ..Self::new(name, format!("{project}/{list}?state=all{sort}")) }
    }

    fn keeps(&self, row: &Value) -> bool {
        let author = [&row["user"]["login"], &row["author"]["username"], &row["author"]["login"]];
        let author = author.iter().find_map(|name| name.as_str()).unwrap_or_default();
        let wanted = self.author.as_deref().map(|name| name.trim().trim_start_matches('@'));
        self.issues.is_none_or(|issues| issues == row["pull_request"].is_null())
            && wanted.is_none_or(|name| name.eq_ignore_ascii_case(author))
    }
}

/// Counts the events dated after the last look, up to the forge's clock at this one.
struct Tally {
    /// The forge's clock at the last look. None at the first one.
    last: Option<i64>,
    /// Events already counted in that very second: others can still come with the same date.
    known: BTreeSet<String>,
    now: i64,
    found: BTreeSet<String>,
    edge: BTreeSet<String>,
}

impl Tally {
    fn new(before: Option<&Value>, clock: i64) -> Self {
        let last = before.and_then(|seen| seen["at"].as_i64());
        let ids = before.and_then(|seen| seen["ids"].as_array()).into_iter().flatten();
        let known: BTreeSet<_> = ids.filter_map(|id| id.as_str().map(str::to_owned)).collect();
        let now = clock.max(last.unwrap_or(0));
        let edge = if last == Some(now) { known.clone() } else { BTreeSet::new() };
        Self { last, known, now, found: BTreeSet::new(), edge }
    }

    /// Reads one page. True once the rest of the list is older than the last look.
    fn read(&mut self, feed: &Feed, rows: &[Value]) -> bool {
        for row in rows {
            let order = feed.order.and_then(|field| stamp(&row[field]));
            if order.zip(self.last).is_some_and(|(order, last)| order < last) {
                return true;
            }
            // What is dated after this look belongs to the next one.
            let when = stamp(&row[feed.at]).filter(|when| *when <= self.now && feed.keeps(row));
            let number =
                ["number", "iid", "tag_name", "id"].iter().map(|field| &row[field]).find(|value| !value.is_null());
            let (Some(when), Some(id)) = (when, number) else { continue };
            let id = id.as_str().map_or_else(|| id.to_string(), str::to_owned);
            if when == self.now {
                self.edge.insert(id.clone());
            }
            if self.last.is_some_and(|last| when > last || when == last && !self.known.contains(&id)) {
                self.found.insert(id);
            }
        }
        // The first look only needs the clock.
        self.last.is_none()
    }

    fn shown(self, feed: &Feed, place: &str, overflow: bool) -> Shown {
        let event = if overflow {
            // More happened than was read: better a launch too many than an event lost.
            Some(format!("many {}{place}", feed.name))
        } else if self.found.is_empty() {
            None
        } else {
            let first: Vec<_> = self.found.iter().take(10).map(|id| format!("#{id}")).collect();
            Some(format!("{} {}{place}: {}", self.found.len(), feed.name, first.join(", ")))
        };
        Shown { seen: json!({ "at": self.now, "ids": self.edge }), event }
    }
}

async fn activity(repo: &Repository, feed: Feed, before: Option<&Value>) -> Result<Shown, String> {
    let last = before.and_then(|seen| jiff::Timestamp::from_millisecond(seen["at"].as_i64()?).ok());
    let since = match (feed.order, last) {
        (None, Some(last)) => format!("&since={}", last.strftime("%Y-%m-%dT%H:%M:%SZ")),
        _ => String::new(),
    };
    let mut tally: Option<Tally> = None;
    let mut overflow = false;
    for page in 1..=PAGES {
        let paging = if feed.paged { format!("&page={page}") } else { String::new() };
        let route = format!("{}&{}={PAGE}{since}{paging}", feed.route, feed.size);
        let (date, body) = request(repo, &route).await?;
        let rows = body.as_array().ok_or_else(|| format!("{} sent an unexpected answer", repo.host))?;
        let tally = match &mut tally {
            Some(tally) => tally,
            None => {
                let date = date.ok_or_else(|| format!("{} did not date its answer", repo.host))?;
                tally.insert(Tally::new(before, date))
            }
        };
        if tally.read(&feed, rows) || rows.len() < PAGE || feed.short {
            break;
        }
        overflow = !feed.paged || page == PAGES;
        if overflow {
            break;
        }
    }
    let place = if repo.repository.is_empty() { String::new() } else { format!(" in {}", repo.repository) };
    let tally = tally.ok_or("The forge was not read")?;
    Ok(tally.shown(&feed, &place, overflow))
}

fn stamp(value: &Value) -> Option<i64> {
    Some(value.as_str()?.parse::<jiff::Timestamp>().ok()?.as_millisecond())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_condition_that_could_reach_elsewhere_is_refused() {
        for condition in [
            json!({ "kind": "files-changed", "paths": ["../secret"] }),
            json!({ "kind": "files-changed", "paths": [] }),
            json!({ "kind": "branch-commits", "ref": "--upload-pack=x" }),
            json!({ "kind": "github-issue", "repository": "owner/../x" }),
            json!({ "kind": "github-issue", "repository": "owner/name?state=open" }),
            json!({ "kind": "remote-branch-commits", "provider": "gitea", "host": "-x", "repository": "a/b", "ref": "m" }),
            json!({ "kind": "repository-activity", "provider": "github", "host": "github.com", "repository": "a/b" }),
            json!({ "kind": "repository-activity", "provider": "github", "host": "github.com", "repository": "a/b",
                "event": "issue-created", "activity": "all" }),
            json!({ "kind": "unknown" }),
        ] {
            assert!(check(&condition).is_err(), "{condition}");
        }
    }

    #[tokio::test]
    async fn files_show_a_change_only_after_a_first_look() {
        let root = crate::shared::test_dir("mission-signals-files");
        std::fs::create_dir_all(&root).unwrap();
        let condition = json!({ "kind": "files-changed", "paths": ["a.txt", "later.txt"] });
        std::fs::write(root.join("a.txt"), "1").unwrap();
        let first = look(&root, &condition, None).await.unwrap();
        assert_eq!(first.event, None);
        assert_eq!(look(&root, &condition, Some(&first.seen)).await.unwrap(), first);
        std::fs::write(root.join("later.txt"), "").unwrap();
        let second = look(&root, &condition, Some(&first.seen)).await.unwrap();
        assert!(second.event.is_some());
        // An unreadable project must never look like deleted files.
        assert!(look(&root.join("gone"), &condition, Some(&second.seen)).await.is_err());
    }

    #[test]
    fn each_event_counts_once_even_within_one_second() {
        let feed = Feed::events(Provider::GitHub, "a/b", Event::PullRequestMerged, Some("@Ana".into()));
        let row = |number: u64, login: &str, merged: Value, updated: &str| json!({ "number": number, "user": { "login": login }, "merged_at": merged, "updated_at": updated });
        let time = |second: u32| format!("2026-12-23T10:00:{second:02}Z");
        let clock = |second: u32| stamp(&json!(time(second))).unwrap();
        let look = |before: Option<&Value>, now: u32, rows: &[Value]| {
            let mut tally = Tally::new(before, clock(now));
            let reached = tally.read(&feed, rows);
            (tally.shown(&feed, "", false), reached)
        };

        // The first look starts from now, whatever was merged before, and remembers this very second.
        let (first, _) = look(None, 10, &[row(1, "ana", json!(time(10)), &time(10))]);
        assert_eq!(first.event, None);
        let rows = [
            row(4, "ana", json!(time(21)), &time(21)),
            row(3, "bob", json!(time(15)), &time(15)),
            row(5, "ana", Value::Null, &time(12)),
            row(2, "ana", json!(time(10)), &time(10)),
            row(1, "ana", json!(time(10)), &time(10)),
            row(9, "ana", json!(time(1)), &time(9)),
        ];
        let (second, reached) = look(Some(&first.seen), 20, &rows);
        assert_eq!((second.event.as_deref(), reached), (Some("1 pull requests merged: #2"), true));
        let (third, _) = look(Some(&second.seen), 30, &rows);
        assert_eq!(third.event.as_deref(), Some("1 pull requests merged: #4"));
        let (last, _) = look(Some(&third.seen), 30, &rows);
        assert_eq!(last, Shown { event: None, ..third });
    }
}
