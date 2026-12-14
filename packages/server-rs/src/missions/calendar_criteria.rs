//! Client bounds for the criteria produced by `project_launch_when`.
//! Keep in sync with `codenomad-client/src/missions/launch.rs`. Mapping already
//! checks required fields, enum values, paths, duplicates and criterion counts.
use chrono::{Datelike, NaiveDateTime};
use serde_json::Value;

pub(super) fn decodable(item: &Value) -> bool {
    let text = |key: &str| item[key].as_str().unwrap_or_default();
    let zone = text("zone");
    let valid_zone = || {
        (1..=100).contains(&zone.encode_utf16().count())
            && !zone.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    };
    match text("kind") {
        "cron" => valid_zone() && text("expression").encode_utf16().count() <= 512,
        "at" => {
            let at = text("at");
            valid_zone()
                && at.len() == 16
                && NaiveDateTime::parse_from_str(at, "%Y-%m-%dT%H:%M")
                    .is_ok_and(|t| t.year() >= 2000 && t.format("%Y-%m-%dT%H:%M").to_string() == at)
        }
        "files-changed" => true,
        "branch-commits" => {
            let dir = text("directory");
            dir.encode_utf16().count() <= 4096 && !dir.contains('\0') && branch(text("ref"))
        }
        "remote-branch-commits" | "repository-activity" => {
            let repo = text("repository");
            let host = text("host");
            repo.len() <= 1024
                && repo.contains('/')
                && repo.split('/').all(|part| segment(part) && !part.bytes().all(|b| b == b'.'))
                && host.len() <= 253
                && reqwest::Url::parse(&format!("https://{host}")).is_ok_and(|url| {
                    use url::Position;
                    &url[Position::BeforeHost..Position::AfterPort] == host
                })
                && item["ref"].as_str().is_none_or(branch)
                && item["author"].as_str().is_none_or(|a| author(a, false))
        }
        "github-notification" | "github-security-alert" | "github-pull-request" | "github-issue" => {
            item["repository"].as_str().is_none_or(|repo| {
                repo.split_once('/').is_some_and(|(owner, name)| {
                    github_id(owner) && name.len() <= 100 && !matches!(name, "." | "..") && segment(name)
                })
            }) && item["author"].as_str().is_none_or(|a| author(a, true))
        }
        _ => false,
    }
}

fn branch(value: &str) -> bool {
    (12..=1024).contains(&value.encode_utf16().count())
        && !value.contains("..")
        && !value.contains("@{")
        && !value.chars().any(char::is_whitespace)
        && !value.bytes().any(|b| b.is_ascii_control() || b"~^:?*[\\".contains(&b))
        && value
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with('.') && !part.ends_with(".lock"))
}

fn segment(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn github_id(value: &str) -> bool {
    (1..=39).contains(&value.len())
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn author(value: &str, github: bool) -> bool {
    let body = value.strip_prefix('@').unwrap_or(value);
    let name = body.strip_suffix("[bot]").unwrap_or(body);
    value.len() <= 100 && if github { github_id(name) } else { segment(name) && !name.starts_with(['.', '-']) }
}
