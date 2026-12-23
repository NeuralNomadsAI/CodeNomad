//! Read-only views of issues and pull requests in the checkout's forge repository.
mod branches;
pub(super) mod transport;

use super::repository_source::{self, Provider, Repository};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{path::Path, sync::LazyLock, time::Duration};
use tokio::sync::Semaphore;

const PAGE_SIZE: u64 = 20;
const MAX_PAGE: u64 = 50;
const MAX_NUMBER: u64 = 999_999_999;
static SLOTS: LazyLock<Semaphore> = LazyLock::new(|| Semaphore::new(4));

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    Issue,
    PullRequest,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct List {
    kind: Kind,
    #[serde(default)]
    query: String,
    page: u64,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Target {
    kind: Kind,
    number: u64,
    repository: String,
}

impl Target {
    pub(crate) fn valid(&self) -> bool {
        (1..=MAX_NUMBER).contains(&self.number) && self.repository.len() <= 4096
    }

    pub(crate) fn branch(&self) -> String {
        branches::branch(self.kind, self.number)
    }

    pub(crate) async fn revision(&self, checkout: &Path) -> Result<Option<String>, crate::Error> {
        branches::revision(checkout, self).await
    }

    pub(crate) async fn ensure_branch<F: Future<Output = Result<(), crate::Error>> + Send>(
        &self,
        checkout: &Path,
        admit: impl Fn() -> F + Send + Sync,
    ) -> Result<String, crate::Error> {
        branches::ensure(checkout, self, admit).await
    }
}

fn unavailable(reason: &str) -> Value {
    json!({"status":"unavailable","reason":reason})
}

pub(crate) async fn linked_branches(checkout: &Path) -> Result<(String, Vec<Value>), crate::Error> {
    branches::list(checkout).await
}

fn exact_number(query: &str) -> Option<u64> {
    let number = query.strip_prefix('#').unwrap_or(query);
    if number.is_empty() || number.len() > 9 || !number.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    number.parse().ok()
}

fn github_words(query: &str) -> String {
    query
        .split_whitespace()
        .map(|term| term.replace(['"', '(', ')', ':', '\\'], ""))
        .filter(|term| !term.is_empty() && !matches!(term.as_str(), "OR" | "AND" | "NOT"))
        .map(|term| format!(" \"{term}\""))
        .collect()
}

fn api_path(repo: &Repository, kind: Kind, query: &str, page: u64, exact: Option<u64>) -> String {
    let path = &repo.repository;
    let issue = kind == Kind::Issue;
    let gitlab = if issue { "issues" } else { "merge_requests" };
    if let Some(number) = exact {
        return match repo.provider {
            Provider::GitLab => format!("projects/{}/{gitlab}/{number}", path.replace('/', "%2F")),
            _ => format!("repos/{path}/issues/{number}"),
        };
    }
    let mut params = url::form_urlencoded::Serializer::new(String::new());
    params.append_pair("page", &page.to_string());
    if repo.provider != Provider::Gitea {
        params.append_pair("per_page", &PAGE_SIZE.to_string());
    }
    let route = match repo.provider {
        Provider::GitHub => {
            let kind = if issue { "issue" } else { "pr" };
            params
                .append_pair("q", &format!("repo:{path} is:{kind} is:open{}", github_words(query)))
                .append_pair("sort", "updated")
                .append_pair("order", "desc");
            "search/issues".to_owned()
        }
        Provider::GitLab => {
            params.append_pair("state", "opened").append_pair("order_by", "updated_at").append_pair("sort", "desc");
            if !query.is_empty() {
                params.append_pair("search", query).append_pair("in", "title,description");
            }
            format!("projects/{}/{gitlab}", path.replace('/', "%2F"))
        }
        Provider::Gitea => {
            params
                .append_pair("state", "open")
                .append_pair("type", if issue { "issues" } else { "pulls" })
                .append_pair("limit", &PAGE_SIZE.to_string());
            if !query.is_empty() {
                params.append_pair("q", query);
            }
            format!("repos/{path}/issues")
        }
    };
    format!("{route}?{}", params.finish())
}

fn web_url(repo: &Repository, kind: Kind, number: u64) -> String {
    let collection = match (repo.provider, kind) {
        (Provider::GitLab, Kind::Issue) => "-/issues",
        (Provider::GitLab, Kind::PullRequest) => "-/merge_requests",
        (_, Kind::Issue) => "issues",
        (Provider::GitHub, Kind::PullRequest) => "pull",
        (Provider::Gitea, Kind::PullRequest) => "pulls",
    };
    format!("https://{}/{}/{collection}/{number}", repo.host, repo.repository)
}

fn text(value: &Value, max: usize) -> Option<String> {
    Some(value.as_str()?.chars().take(max).collect())
}

fn item(repo: &Repository, raw: &Value, kind: Kind) -> Option<Value> {
    let gitlab = repo.provider == Provider::GitLab;
    if !gitlab && (kind == Kind::PullRequest) != raw["pull_request"].is_object() {
        return None;
    }
    let number = raw[if gitlab { "iid" } else { "number" }].as_u64().filter(|n| (1..=MAX_NUMBER).contains(n))?;
    let url = web_url(repo, kind, number);
    let reported = raw[if gitlab { "web_url" } else { "html_url" }].as_str()?;
    let gitlab_work_item = gitlab
        && kind == Kind::Issue
        && reported.eq_ignore_ascii_case(&format!("https://{}/{}/-/work_items/{number}", repo.host, repo.repository));
    if !reported.eq_ignore_ascii_case(&url) && !gitlab_work_item {
        return None;
    }
    let state = match raw["state"].as_str()? {
        "open" | "opened" => "open",
        "merged" => "merged",
        "closed" if !raw["pull_request"]["merged_at"].is_null() || raw["pull_request"]["merged"] == true => "merged",
        "closed" => "closed",
        _ => return None,
    };
    let labels: Vec<_> = raw["labels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|label| text(if label.is_object() { &label["name"] } else { label }, 120))
        .take(32)
        .collect();
    Some(json!({
        "kind": kind, "number": number, "title": text(&raw["title"], 500)?, "state": state,
        "draft": raw["draft"] == true || raw["pull_request"]["draft"] == true, "labels": labels,
        "author": text(if gitlab { &raw["author"]["username"] } else { &raw["user"]["login"] }, 160),
        "updatedAt": text(&raw["updated_at"], 64),
    }))
}

pub(crate) async fn list(directory: &Path, input: Value) -> Option<Value> {
    let List { kind, query, page } = serde_json::from_value(input).ok()?;
    if !(1..=MAX_PAGE).contains(&page) || query.len() > 1024 {
        return None;
    }
    let Ok(_slot) = SLOTS.try_acquire() else { return Some(unavailable("busy")) };
    let result = tokio::time::timeout(Duration::from_secs(14), async {
        let repo = repository_source::resolve(directory).await?;
        let exact = exact_number(query.trim());
        let route = api_path(&repo, kind, query.trim(), page, exact);
        let reply = transport::read(&repo, &route).await?;
        let repository =
            json!({"provider":repo.provider,"host":repo.host,"path":repo.repository,"access":reply.access});
        if exact.is_some() && reply.status == 404 {
            return Ok(json!({"status":"ok","repository":repository,"items":[],"page":1,"hasMore":false}));
        }
        let header = |name| reply.headers.get(name).and_then(|value| value.to_str().ok());
        if reply.status == 429 || (reply.status == 403 && header("x-ratelimit-remaining") == Some("0")) {
            return Err("rate_limited");
        }
        if matches!(reply.status, 401 | 403 | 404 | 422) {
            return Err("sign_in");
        }
        if !(200..300).contains(&reply.status) {
            return Err("unavailable");
        }
        let body: Value = serde_json::from_slice(&reply.body).map_err(|_| "unavailable")?;
        if exact.is_some() {
            let items: Vec<_> = item(&repo, &body, kind).into_iter().collect();
            return Ok(json!({"status":"ok","repository":repository,"items":items,"page":1,"hasMore":false}));
        }
        let rows = if repo.provider == Provider::GitHub { &body["items"] } else { &body };
        let rows = rows.as_array().ok_or("unavailable")?;
        let items: Vec<_> = rows.iter().take(PAGE_SIZE as usize).filter_map(|raw| item(&repo, raw, kind)).collect();
        let total = match repo.provider {
            Provider::GitHub => body["total_count"].as_u64(),
            Provider::GitLab => header("x-total").and_then(|n| n.parse().ok()),
            Provider::Gitea => header("x-total-count").and_then(|n| n.parse().ok()),
        };
        let has_more = match repo.provider {
            Provider::GitLab if header("x-next-page").is_some() => header("x-next-page") != Some(""),
            Provider::Gitea if header("link").is_some() => header("link").is_some_and(|s| s.contains("rel=\"next\"")),
            _ => total.map_or(rows.len() as u64 == PAGE_SIZE, |n| page * PAGE_SIZE < n),
        };
        Ok(json!({"status":"ok","repository":repository,"items":items,"total":total,"page":page,
            "hasMore":has_more && page < MAX_PAGE}))
    })
    .await
    .unwrap_or(Err("unavailable"));
    Some(result.unwrap_or_else(unavailable))
}

pub(crate) async fn open(directory: &Path, input: Value) -> Option<Value> {
    let target: Target = serde_json::from_value(input).ok()?;
    if !target.valid() {
        return None;
    }
    let Ok(_slot) = SLOTS.try_acquire() else { return Some(unavailable("busy")) };
    let result = tokio::time::timeout(Duration::from_secs(10), repository_source::resolve(directory))
        .await
        .unwrap_or(Err("unavailable"));
    Some(match result {
        Ok(repo) if target.repository == format!("{}/{}", repo.host, repo.repository) => {
            json!({"status":"ok","url":web_url(&repo, target.kind, target.number)})
        }
        Ok(_) => unavailable("repository_changed"),
        Err(reason) => unavailable(reason),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repository(provider: Provider, host: &str) -> Repository {
        Repository {
            provider,
            host: host.into(),
            repository: "team/project".into(),
            remote: "origin".into(),
            tea_login: None,
        }
    }

    #[test]
    fn queries_use_the_current_repository_and_the_forges_own_collections() {
        let github = repository(Provider::GitHub, "github.com");
        let query = api_path(&github, Kind::Issue, "repo:other/project OR words", 2, None);
        let (_, params) = query.split_once('?').unwrap();
        let search = url::form_urlencoded::parse(params.as_bytes()).find(|(k, _)| k == "q").unwrap().1;
        assert_eq!(search, r#"repo:team/project is:issue is:open "repoother/project" "words""#);
        assert_eq!(exact_number("#005"), Some(5));
        let gitlab = repository(Provider::GitLab, "gitlab.com");
        assert_eq!(api_path(&gitlab, Kind::PullRequest, "", 1, Some(5)), "projects/team%2Fproject/merge_requests/5");
        let gitea = repository(Provider::Gitea, "codeberg.org");
        let path = api_path(&gitea, Kind::PullRequest, "a & b", 1, None);
        assert!(path.starts_with("repos/team/project/issues?"));
        assert!(path.contains("type=pulls") && path.contains("q=a+%26+b"));
    }

    #[test]
    fn an_exact_item_cannot_change_kind_or_repository() {
        for (provider, host, url) in [
            (Provider::GitHub, "github.com", "https://github.com/team/project/pull/42"),
            (Provider::GitLab, "gitlab.com", "https://gitlab.com/team/project/-/merge_requests/42"),
            (Provider::Gitea, "codeberg.org", "https://codeberg.org/team/project/pulls/42"),
        ] {
            let repo = repository(provider, host);
            assert_eq!(web_url(&repo, Kind::PullRequest, 42), url);
            let mut raw = json!({"iid":42,"number":42,"state":"closed","title":"A change","html_url":url,"web_url":url,
                "pull_request":{"merged":true},"labels":["help wanted",{"name":"docs"}]});
            let normalized = item(&repo, &raw, Kind::PullRequest).unwrap();
            assert_eq!(normalized["state"], "merged");
            assert_eq!(normalized["labels"], json!(["help wanted", "docs"]));
            assert!(item(&repo, &raw, Kind::Issue).is_none());
            raw["web_url"] = json!("https://example.com/team/project/-/merge_requests/42");
            raw["html_url"] = json!("https://example.com/team/project/pull/42");
            assert!(item(&repo, &raw, Kind::PullRequest).is_none());
        }
    }

    #[test]
    fn gitlab_issues_can_use_the_work_items_web_route() {
        let repo = repository(Provider::GitLab, "gitlab.com");
        let raw = json!({"iid":8836,"state":"opened","title":"Issue",
            "web_url":"https://gitlab.com/team/project/-/work_items/8836"});
        assert_eq!(item(&repo, &raw, Kind::Issue).unwrap()["number"], 8836);
        assert!(item(&repo, &raw, Kind::PullRequest).is_none());
    }
}
