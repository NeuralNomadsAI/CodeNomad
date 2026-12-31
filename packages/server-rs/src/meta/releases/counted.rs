//! The counted update check: it answers like GitHub's `releases/latest`, and counts the versions in
//! use without identifying anyone.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use reqwest::Url;

use crate::{config::VERSION, release_sources::FreeSources};

const URL: &str = "https://updates.neuralnomadsai.org/releases/latest";
/// At startup, then once a day: the monitor polls far more often than a count needs, and than the
/// service's free request quota allows.
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
static COUNTED: Mutex<Option<Instant>> = Mutex::new(None);

/// The newest stable tag, from the counted check when one is due, else from GitHub.
pub(super) async fn stable_tag(free: &FreeSources, official: bool, repo: &str, feed: &str) -> Option<String> {
    let last = *COUNTED.lock().unwrap();
    let kind = if last.is_none() { "startup" } else { "periodic" };
    let check = (official && last.is_none_or(|at| at.elapsed() >= DAY))
        .then(|| {
            let os = std::env::consts::OS;
            let params = [("client", "codenomad-cli"), ("v", VERSION), ("feed", feed), ("os", os), ("kind", kind)];
            Url::parse_with_params(URL, params).ok()
        })
        .flatten();
    first_tag(free, check, repo).await
}

pub(super) async fn first_tag(free: &FreeSources, check: Option<Url>, repo: &str) -> Option<String> {
    if let Some(check) = check
        && let Some(tag) = free.redirect_tag(check, repo).await
    {
        *COUNTED.lock().unwrap() = Some(Instant::now());
        return Some(tag);
    }
    free.stable_redirect_tag(repo).await
}
