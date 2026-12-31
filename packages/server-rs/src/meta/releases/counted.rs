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

/// The counted check, when one is due. Taking it spends the day, even if the service does not answer.
pub(super) fn take_check(feed: &str) -> Option<Url> {
    let mut last = COUNTED.lock().unwrap();
    if last.is_some_and(|at| at.elapsed() < DAY) {
        return None;
    }
    *last = Some(Instant::now());
    let params = [("client", "codenomad-cli"), ("v", VERSION), ("feed", feed), ("os", std::env::consts::OS)];
    Url::parse_with_params(URL, params).ok()
}

/// The newest stable tag, from the counted check when there is one, else from GitHub.
pub(super) async fn stable_tag(free: &FreeSources, check: Option<Url>, repo: &str) -> Option<String> {
    if let Some(check) = check
        && let Some(tag) = free.redirect_tag(check, repo).await
    {
        return Some(tag);
    }
    free.stable_redirect_tag(repo).await
}
