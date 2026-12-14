//! Background offer for the Preview feed, separate from the desktop installer.
use std::{
    cmp::Ordering,
    path::Path,
    sync::{LazyLock, Mutex},
    time::{Duration, SystemTime},
};

use reqwest::{Client, Url};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::{Shared, config::VERSION, settings::Settings};

const REPO: &str = "NeuralNomadsAI/CodeNomad";
const INTERVAL: Duration = Duration::from_secs(15 * 60);
const MAX_RELEASE_PAGES: usize = 20;
const PAGE_SIZE: usize = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ConfigStamp {
    Missing,
    Present {
        len: u64,
        modified: SystemTime,
        #[cfg(unix)]
        dev: u64,
        #[cfg(unix)]
        ino: u64,
    },
}

impl ConfigStamp {
    fn read(path: &Path) -> Option<Self> {
        match std::fs::metadata(path) {
            Ok(meta) => {
                let modified = meta.modified().ok()?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    Some(Self::Present { len: meta.len(), modified, dev: meta.dev(), ino: meta.ino() })
                }
                #[cfg(not(unix))]
                {
                    Some(Self::Present { len: meta.len(), modified })
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Some(Self::Missing),
            Err(_) => None,
        }
    }
}

struct State {
    feed: &'static str,
    config_stamp: Option<ConfigStamp>,
    update: Option<Value>,
    rune_update: Option<Value>,
    latest_stable: Option<(String, String)>,
    latest_stable_generation: u64,
    latest_stable_rune: Option<Value>,
    latest_stable_rune_generation: u64,
    stable_checked: bool,
    in_flight: usize,
    /// True on initial startup in `stable` mode, on periodic poll ticks, and when switching to
    /// `stable` before any release list has been fetched (and none is in flight).
    stable_due: bool,
    generation: u64,
}

type OfferResult = Result<Option<Value>, ()>;

impl State {
    fn apply_updates(&mut self, update: OfferResult, rune_update: OfferResult) {
        // A previous unified offer belongs to Rune if the legacy client now has its own release.
        if self.update.as_ref().is_some_and(|offer| offer["rune"] == true) {
            self.rune_update = self.update.take();
        }
        if let Ok(offer) = update {
            self.update = offer;
        }
        self.update.get_or_insert(Value::Null);
        if let Ok(offer) = rune_update {
            self.rune_update = offer;
        }
    }
}

pub(crate) struct Monitor {
    state: Mutex<State>,
    changed: Notify,
}

struct InFlightGuard {
    app: Shared,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        let mut state = self.app.releases.state.lock().unwrap_or_else(|e| e.into_inner());
        state.in_flight = state.in_flight.saturating_sub(1);
        if state.feed == "stable" && !state.stable_checked && state.in_flight == 0 && !state.stable_due {
            state.stable_due = true;
            self.app.releases.changed.notify_one();
        }
    }
}

impl Monitor {
    pub(crate) fn new(settings: &Settings) -> Self {
        let (feed, config_stamp) = settings.with_server_owner_locked(|server| {
            (super::update_feed(server), ConfigStamp::read(&settings.location.config))
        });
        Self {
            state: Mutex::new(State {
                feed,
                config_stamp,
                update: (feed == "stable").then_some(Value::Null),
                rune_update: None,
                latest_stable: None,
                latest_stable_generation: 0,
                latest_stable_rune: None,
                latest_stable_rune_generation: 0,
                stable_checked: false,
                in_flight: 0,
                stable_due: feed == "stable",
                generation: 0,
            }),
            changed: Notify::new(),
        }
    }

    pub(crate) fn snapshot(&self) -> (&'static str, Option<Value>, Option<Value>, Option<(String, String)>) {
        let state = self.state.lock().unwrap();
        (state.feed, state.update.clone(), state.rune_update.clone(), state.latest_stable.clone())
    }

    pub(crate) fn update_feed(&self, settings: &Settings) {
        if let Some(stamp) = ConfigStamp::read(&settings.location.config)
            && self.state.lock().unwrap().config_stamp == Some(stamp)
        {
            return;
        }
        settings.with_server_owner_locked(|server| {
            let stamp = ConfigStamp::read(&settings.location.config);
            let feed = super::update_feed(server);
            let mut state = self.state.lock().unwrap();
            state.config_stamp = stamp;
            apply_feed(&mut state, &self.changed, feed);
        });
    }

    pub(crate) fn record_feed(&self, feed: &'static str, config_path: &Path) {
        let stamp = ConfigStamp::read(config_path);
        let mut state = self.state.lock().unwrap();
        state.config_stamp = stamp;
        apply_feed(&mut state, &self.changed, feed);
    }

    #[cfg(test)]
    pub(crate) fn set_feed(&self, feed: &'static str) {
        let mut state = self.state.lock().unwrap();
        state.config_stamp = None;
        apply_feed(&mut state, &self.changed, feed);
    }
}

fn apply_feed(state: &mut State, changed: &Notify, feed: &'static str) {
    if state.feed != feed {
        state.feed = feed;
        state.generation = state.generation.wrapping_add(1);
        if feed == "stable" {
            state.update = Some(Value::Null);
            state.rune_update = state.latest_stable_rune.clone();
            state.stable_due = !state.stable_checked && state.in_flight == 0;
        } else {
            state.update = None;
            state.rune_update = None;
            state.stable_due = false;
        }
        changed.notify_one();
    }
}

pub(crate) async fn run(app: Shared, shutdown: CancellationToken) {
    let url = match crate::bench::releases_fixture() {
        Some(url) => url,
        None if crate::bench::isolated_opencode() => return,
        None => Url::parse("https://api.github.com/").unwrap(),
    };
    let repo = std::env::var("CODENOMAD_GITHUB_REPO").unwrap_or_else(|_| REPO.into());
    run_with_base(app, shutdown, url, repo).await;
}

pub(crate) async fn run_with_base(app: Shared, shutdown: CancellationToken, url: Url, repo: String) {
    let monitor = &app.releases;
    let repo = repo.trim().to_owned();
    let parts: Vec<_> = repo.split('/').collect();
    if parts.len() != 2 || parts.iter().any(|p| p.is_empty() || p.chars().any(char::is_whitespace)) {
        return;
    }
    let mut client = Client::builder().user_agent("CodeNomad-CLI").timeout(Duration::from_secs(15));
    if url.scheme() == "http" {
        client = client.no_proxy().redirect(reqwest::redirect::Policy::none());
    }
    let Ok(client) = client.build() else { return };
    loop {
        let (feed, generation, need_stable) = {
            let state = monitor.state.lock().unwrap();
            (state.feed, state.generation, state.stable_due)
        };
        if feed == "preview" || feed == "alpha" {
            // Spawn so a mid-flight feed switch detaches rather than aborting:
            // Both offers stay strictly fenced by `generation`/`feed`, while `latest_stable`
            // and `latest_stable_rune` still populate from the already-started response without
            // firing an extra request.
            monitor.state.lock().unwrap().in_flight += 1;
            let app_task = app.clone();
            let client_task = client.clone();
            let url_task = url.clone();
            let repo_task = repo.clone();
            let shutdown_task = shutdown.clone();
            let handle = tokio::spawn(async move {
                let _in_flight = InFlightGuard { app: app_task.clone() };
                let result = tokio::select! {
                    biased;
                    _ = shutdown_task.cancelled() => return,
                    result = latest(&client_task, url_task, &repo_task, VERSION, feed) => result,
                };
                if let Ok(Offers { update, rune_update, stable, stable_rune }) = result {
                    let mut state = app_task.releases.state.lock().unwrap();
                    if state.generation == generation && state.feed == feed {
                        state.apply_updates(update, rune_update);
                    }
                    if !state.stable_checked || generation >= state.latest_stable_rune_generation {
                        state.latest_stable_rune = stable_rune;
                        state.latest_stable_rune_generation = generation;
                        if state.feed == "stable" {
                            state.rune_update = state.latest_stable_rune.clone();
                        }
                    }
                    state.stable_checked = true;
                    state.stable_due = false;
                    if let Some(stable) = stable
                        && (state.latest_stable.is_none() || generation >= state.latest_stable_generation)
                    {
                        state.latest_stable = Some(stable);
                        state.latest_stable_generation = generation;
                    }
                }
            });
            let abort = handle.abort_handle();
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => {
                    abort.abort();
                    return;
                }
                _ = monitor.changed.notified() => continue,
                _ = handle => {}
            }
        } else if need_stable {
            tokio::select! {
                biased;
                _ = shutdown.cancelled() => return,
                _ = monitor.changed.notified() => continue,
                result = latest_stable_only(&client, url.clone(), &repo, VERSION) => {
                    if let Ok((rune_offer, stable)) = result {
                        let mut state = monitor.state.lock().unwrap();
                        if state.generation == generation && state.feed == "stable" {
                            state.update = Some(Value::Null);
                            if !state.stable_checked || generation >= state.latest_stable_rune_generation {
                                state.latest_stable_rune = rune_offer;
                                state.latest_stable_rune_generation = generation;
                            }
                            state.rune_update = state.latest_stable_rune.clone();
                            state.stable_checked = true;
                            if let Some(stable) = stable
                                && (state.latest_stable.is_none() || generation >= state.latest_stable_generation)
                            {
                                state.latest_stable = Some(stable);
                                state.latest_stable_generation = generation;
                            }
                            state.stable_due = false;
                        }
                    }
                }
            }
        }
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = monitor.changed.notified() => (),
            _ = tokio::time::sleep(INTERVAL) => {
                let mut state = monitor.state.lock().unwrap();
                if state.feed == "stable" {
                    state.stable_due = true;
                }
            }
        }
    }
}

fn tag(value: &Value) -> &str {
    value["tag_name"].as_str().filter(|s| !s.is_empty()).or(value["name"].as_str()).unwrap_or_default()
}
fn version(tag: &str) -> &str {
    let tag = crate::shared::js_trim(tag);
    tag.strip_prefix("rune-v")
        .or_else(|| tag.strip_prefix("rune-V"))
        .or_else(|| tag.strip_prefix(['v', 'V']))
        .unwrap_or(tag)
}
fn is_rune_stable_tag(tag: &str) -> bool {
    let trimmed = crate::shared::js_trim(tag);
    let has_prefix = trimmed.starts_with("rune-v")
        || trimmed.starts_with("rune-V")
        || trimmed.starts_with('v')
        || trimmed.starts_with('V');
    let ver = version(trimmed);
    has_prefix && !ver.is_empty() && !ver.contains('-') && ver.as_bytes()[0].is_ascii_digit()
}
fn timestamp(release: &Value) -> i64 {
    release["published_at"]
        .as_str()
        .or(release["created_at"].as_str())
        .and_then(|date| chrono::DateTime::parse_from_rfc3339(date).ok())
        .map_or(0, |value| value.timestamp_millis())
}
fn listed(release: &Value) -> bool {
    release["draft"] != true && !version(tag(release)).is_empty()
}

pub(crate) fn compare_versions(a: &str, b: &str) -> Ordering {
    fn parse(input: &str) -> ([i64; 3], Option<&str>) {
        let version = version(input);
        let (core, suffix) = version.split_once('-').map_or((version, None), |(core, suffix)| (core, Some(suffix)));
        let mut parts = core.split('.');
        let numbers = std::array::from_fn(|_| {
            let part = parts.next().unwrap_or_default().trim_start();
            let start = usize::from(part.starts_with(['+', '-']));
            let count = part.as_bytes()[start..].iter().take_while(|c| c.is_ascii_digit()).count();
            part[..start + count].parse().unwrap_or(0)
        });
        (numbers, suffix.filter(|s| !s.is_empty()))
    }
    let (a, a_suffix) = parse(a);
    let (b, b_suffix) = parse(b);
    a.cmp(&b).then_with(|| match (a_suffix, b_suffix) {
        (Some(a), Some(b)) => collation().compare(a, b),
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (None, None) => Ordering::Equal,
    })
}

fn collation() -> &'static icu_collator::CollatorBorrowed<'static> {
    static COLLATOR: LazyLock<icu_collator::CollatorBorrowed<'static>> = LazyLock::new(|| {
        let locale = sys_locale::get_locale().and_then(|locale| locale.parse::<icu_locale_core::Locale>().ok());
        icu_collator::Collator::try_new(locale.map(Into::into).unwrap_or_default(), Default::default()).unwrap_or_else(
            |_| {
                icu_collator::Collator::try_new(Default::default(), Default::default())
                    .expect("the compiled root collation is available")
            },
        )
    });
    &COLLATOR
}

async fn get(client: &Client, url: Url, bytes: usize) -> Result<Value, ()> {
    let response = client
        .get(url)
        .header("accept", "application/vnd.github+json")
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| ())?;
    crate::opencode::read_json(response, bytes).await
}

async fn get_optional(client: &Client, url: Url, bytes: usize) -> Result<Option<Value>, ()> {
    let response = client.get(url).header("accept", "application/vnd.github+json").send().await.map_err(|_| ())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let response = response.error_for_status().map_err(|_| ())?;
    crate::opencode::read_json(response, bytes).await.map(Some)
}

fn release_url(repo: &str, release: &Value, release_tag: &str) -> String {
    if let Some(url) = release.get("html_url").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        return url.to_owned();
    }
    let mut url = Url::parse("https://github.com/").unwrap();
    url.path_segments_mut().unwrap().clear().extend(repo.split('/')).extend(["releases", "tag", release_tag]);
    url.to_string()
}

fn stable_release(release: &Value, repo: &str) -> Option<(String, String)> {
    if !listed(release) || release["prerelease"] == true {
        return None;
    }
    let release_tag = tag(release);
    let ver = version(release_tag);
    if ver.is_empty() {
        return None;
    }
    Some((ver.to_owned(), release_url(repo, release, release_tag)))
}

fn stable_from_list(list: &[Value], repo: &str) -> Option<(String, String)> {
    let best = list.iter().filter(|r| listed(r) && r["prerelease"] != true).reduce(|best, r| {
        let ordering =
            timestamp(r).cmp(&timestamp(best)).then_with(|| compare_versions(version(tag(r)), version(tag(best))));
        if ordering.is_gt() { r } else { best }
    })?;
    stable_release(best, repo)
}

async fn latest_stable_endpoint_release(client: &Client, mut base: Url, repo: &str) -> Result<Option<Value>, ()> {
    base.path_segments_mut()
        .map_err(|_| ())?
        .clear()
        .push("repos")
        .extend(repo.split('/'))
        .extend(["releases", "latest"]);
    get_optional(client, base, 2 << 20).await
}

async fn latest_stable_only(
    client: &Client,
    base: Url,
    repo: &str,
    installed: &str,
) -> Result<(Option<Value>, Option<(String, String)>), ()> {
    let mut stable = None;
    if let Ok(Some(release)) = latest_stable_endpoint_release(client, base.clone(), repo).await {
        stable = stable_release(&release, repo);
        if is_rune_stable_tag(tag(&release)) && has_asset(&release, "latest-rune.json") {
            return Ok((stable_rune_offer(&release, repo, installed), stable));
        }
    }
    let mut list_url = base;
    list_url.path_segments_mut().map_err(|_| ())?.clear().push("repos").extend(repo.split('/')).push("releases");
    list_url.query_pairs_mut().append_pair("per_page", &PAGE_SIZE.to_string());
    match get(client, list_url, 16 << 20).await {
        Ok(page) => {
            let list = page.as_array().map(Vec::as_slice).unwrap_or_default();
            let offer = select_latest(list, "stable").and_then(|r| stable_rune_offer(r, repo, installed));
            Ok((offer, stable.or_else(|| stable_from_list(list, repo))))
        }
        Err(()) if stable.is_some() => Ok((None, stable)),
        Err(()) => Err(()),
    }
}

pub(super) fn is_alpha(label: &str) -> bool {
    let Some((_, rest)) = label.split_once('-') else {
        return false;
    };
    let pre = rest.split_once('+').map_or(rest, |(p, _)| p);
    let first = pre.split(['.', '-']).next().unwrap_or("");
    first.eq_ignore_ascii_case("alpha")
}

fn has_asset(release: &Value, name: &str) -> bool {
    release["assets"].as_array().is_some_and(|assets| assets.iter().any(|asset| asset["name"] == name))
}

fn build_offer(release: &Value, repo: &str, newest: &str, newest_tag: &str) -> Value {
    let channel = if is_alpha(newest_tag) {
        "alpha"
    } else if release["prerelease"] == true {
        "preview"
    } else {
        "stable"
    };
    let mut offer = json!({
        "version": newest,
        "tag": newest_tag,
        "url": release_url(repo, release, newest_tag),
        "channel": channel,
    });
    if has_asset(release, "latest-rune.json") {
        offer["rune"] = json!(true);
    }
    if let Some(date) = release.get("published_at").filter(|v| !v.is_null()).or_else(|| release.get("created_at")) {
        offer["publishedAt"] = date.clone();
    }
    if let Some(notes) = release.get("body") {
        offer["notes"] = notes.clone();
    }
    offer
}

fn stable_rune_offer(release: &Value, repo: &str, installed: &str) -> Option<Value> {
    let newest_tag = tag(release);
    if !listed(release)
        || release["prerelease"] == true
        || !is_rune_stable_tag(newest_tag)
        || !has_asset(release, "latest-rune.json")
    {
        return None;
    }
    let current = version(installed);
    let newest = version(newest_tag);
    if current.is_empty() || newest == current || !compare_versions(newest, installed).is_gt() {
        return None;
    }
    Some(build_offer(release, repo, newest, newest_tag))
}

fn newest_matching(list: &[Value], predicate: impl Fn(&Value) -> bool) -> Option<&Value> {
    list.iter()
        .filter(|r| listed(r) && predicate(r))
        .reduce(|best, r| if timestamp(r) > timestamp(best) { r } else { best })
}

fn select_latest<'a>(list: &'a [Value], feed: &str) -> Option<&'a Value> {
    match feed {
        "alpha" => newest_matching(list, |r| has_asset(r, "latest-rune.json")),
        "preview" => newest_matching(list, |r| {
            !is_alpha(tag(r)) && (has_asset(r, "latest.json") || has_asset(r, "latest-rune.json"))
        }),
        "stable" => list
            .iter()
            .filter(|r| {
                listed(r) && r["prerelease"] != true && is_rune_stable_tag(tag(r)) && has_asset(r, "latest-rune.json")
            })
            .reduce(|best, r| {
                let ordering = compare_versions(version(tag(r)), version(tag(best)))
                    .then_with(|| timestamp(r).cmp(&timestamp(best)));
                if ordering.is_gt() { r } else { best }
            }),
        _ => None,
    }
}

struct Offers {
    update: OfferResult,
    rune_update: OfferResult,
    stable: Option<(String, String)>,
    stable_rune: Option<Value>,
}

async fn latest(client: &Client, mut base: Url, repo: &str, installed: &str, feed: &str) -> Result<Offers, ()> {
    let origin = base.clone();
    base.path_segments_mut().map_err(|_| ())?.clear().push("repos").extend(repo.split('/')).push("releases");
    let current = version(installed);
    let mut primary = None;
    let mut compatible = None;
    let mut known = None;
    let mut known_rune = None;
    let mut stable = None;
    let mut stable_rune = None;
    let mut rune_update = Ok(None);
    for page in 1..=MAX_RELEASE_PAGES {
        let mut url = base.clone();
        url.query_pairs_mut().append_pair("per_page", &PAGE_SIZE.to_string());
        if page > 1 {
            url.query_pairs_mut().append_pair("page", &page.to_string());
        }
        let Ok(Value::Array(list)) = get(client, url, 16 << 20).await else {
            if primary.is_none() {
                return Err(());
            }
            rune_update = Err(());
            break;
        };
        stable = stable.or_else(|| stable_from_list(&list, repo));
        stable_rune =
            stable_rune.or_else(|| select_latest(&list, "stable").and_then(|r| stable_rune_offer(r, repo, installed)));
        for release in list.iter().filter(|r| listed(r) && version(tag(r)) == current) {
            known.get_or_insert_with(|| timestamp(release));
            if has_asset(release, "latest-rune.json") {
                known_rune.get_or_insert_with(|| timestamp(release));
            }
        }
        // A legacy-only Preview ends just the legacy scan. Keep only the first candidate per client.
        primary = primary.or_else(|| select_latest(&list, feed).cloned());
        if primary.as_ref().is_some_and(|r| has_asset(r, "latest-rune.json")) {
            break;
        }
        if feed == "preview" {
            compatible = newest_matching(&list, |r| !is_alpha(tag(r)) && has_asset(r, "latest-rune.json")).cloned();
        }
        if compatible.is_some() || list.len() < PAGE_SIZE {
            break;
        }
    }
    if stable.is_none()
        && crate::bench::releases_fixture().is_none()
        && let Ok(Some(release)) = latest_stable_endpoint_release(client, origin, repo).await
    {
        stable = stable_release(&release, repo);
        if stable_rune.is_none() {
            stable_rune = stable_rune_offer(&release, repo, installed);
        }
    }
    let mut offers = Offers { update: Ok(None), rune_update, stable, stable_rune };
    let Some(latest) = primary else { return Ok(offers) };
    let probe = async |prefix: &str| -> Result<Option<i64>, ()> {
        let mut url = base.clone();
        url.path_segments_mut().map_err(|_| ())?.extend(["tags", &format!("{prefix}{current}")]);
        Ok(get_optional(client, url, 2 << 20)
            .await?
            .filter(|r| {
                listed(r) && version(tag(r)) == current && (feed != "alpha" || has_asset(r, "latest-rune.json"))
            })
            .map(|r| timestamp(&r))
            .filter(|&ts| ts != 0))
    };
    // Both clients can need the same exact tag when the installed release is off the page.
    let v_tag = tokio::sync::OnceCell::new();
    let offer = async |release: &Value| -> OfferResult {
        let newest_tag = tag(release);
        let newest = version(newest_tag);
        if current.is_empty() || newest == current {
            return Ok(None);
        }
        let rune = has_asset(release, "latest-rune.json");
        let mut baseline = if rune { known_rune } else { known };
        if baseline.is_none() && rune && !current.contains('-') {
            baseline = probe("rune-v").await?;
        }
        if baseline.is_none() {
            baseline = (*v_tag.get_or_init(|| probe("v")).await)?;
        }
        let newer = baseline.map_or_else(|| compare_versions(newest, installed).is_gt(), |ts| timestamp(release) > ts);
        Ok(newer.then(|| build_offer(release, repo, newest, newest_tag)))
    };
    if let Some(rune) = compatible {
        (offers.update, offers.rune_update) = tokio::join!(offer(&latest), offer(&rune));
    } else if has_asset(&latest, "latest-rune.json") {
        offers.update = Ok(offer(&latest).await?);
    } else {
        offers.update = offer(&latest).await;
    }
    Ok(offers)
}

#[cfg(test)]
#[path = "regression_install.rs"]
mod regression_install;

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    #[test]
    fn fallback_version_order_matches_collated_prereleases() {
        assert!(compare_versions("v1.2.3-dev-éclair", "1.2.3-dev-z").is_lt());
        assert!(compare_versions("1.2.3-dev-1-next", "1.2.3-dev-1+local").is_lt());
        assert!(compare_versions("1.2.3-dev-10", "1.2.3-dev-2").is_lt());
        assert!(compare_versions("1.2.3", "1.2.3-dev-local").is_gt());
        assert!(compare_versions("1.2.4-dev-local", "1.2.3").is_gt());
    }

    #[test]
    fn alpha_and_preview_selection_never_leaks_alpha_into_preview() {
        let releases = vec![
            json!({
                "tag_name": "v0.21.0-alpha-20261129-08f1a3ea",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-11-29T02:00:00Z",
                "assets": [{"name": "latest-rune.json"}]
            }),
            json!({
                "tag_name": "v0.21.0-dev-20261129-11111111",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-11-29T03:00:00Z",
                "assets": [{"name": "latest.json"}]
            }),
            json!({
                "tag_name": "v0.20.1",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-11-20T00:00:00Z",
                "assets": [{"name": "latest.json"}, {"name": "latest-rune.json"}]
            }),
        ];
        // Alpha prioritizes latest-rune.json over a newer Tauri-only latest.json dev release.
        let alpha = select_latest(&releases, "alpha").expect("alpha release selected");
        assert_eq!(alpha["tag_name"], "v0.21.0-alpha-20261129-08f1a3ea");

        // Preview never picks an -alpha release even if it carries both manifests.
        let preview = select_latest(&releases, "preview").expect("preview release selected");
        assert_eq!(preview["tag_name"], "v0.21.0-dev-20261129-11111111");

        // Stable accepts unified vX.Y.Z releases carrying latest-rune.json (and ignores Tauri-only releases without it).
        let stable = select_latest(&releases, "stable").expect("unified stable release selected");
        assert_eq!(stable["tag_name"], "v0.20.1");
        let tauri_only_stable = vec![json!({
            "tag_name": "v0.20.2",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-11-21T00:00:00Z",
            "assets": [{"name": "latest.json"}]
        })];
        assert!(select_latest(&tauri_only_stable, "stable").is_none());

        // When only an -alpha release exists, preview returns None.
        let alpha_only = vec![json!({
            "tag_name": "v0.21.0-ALPHA.1",
            "draft": false,
            "prerelease": true,
            "published_at": "2026-11-29T02:00:00Z",
            "assets": [{"name": "latest.json"}, {"name": "latest-rune.json"}]
        })];
        assert!(select_latest(&alpha_only, "preview").is_none());
        assert_eq!(select_latest(&alpha_only, "alpha").unwrap()["tag_name"], "v0.21.0-ALPHA.1");
    }

    #[tokio::test]
    async fn latest_reports_alpha_channel_and_excludes_alpha_on_preview() {
        let payload = json!([
            {
                "tag_name": "v9.0.0-alpha-20261129-08f1a3ea",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-11-29T02:00:00Z",
                "html_url": "https://example.invalid/alpha",
                "assets": [{"name": "latest-rune.json"}]
            },
            {
                "tag_name": "v8.9.0-dev-20261128-aaaaaaaa",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-11-28T01:00:00Z",
                "html_url": "https://example.invalid/dev",
                "assets": [{"name": "latest.json"}]
            },
            {
                "tag_name": "v8.0.0",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-11-20T00:00:00Z",
                "html_url": "https://example.invalid/stable",
                "assets": [{"name": "latest.json"}]
            }
        ])
        .to_string();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let (status, body) = if head.contains("/releases?per_page=30 ") {
                    ("200 OK", payload.as_str())
                } else {
                    ("404 Not Found", "{}")
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let base = Url::parse(&origin).unwrap();

        let Offers { update: alpha_offer, stable, .. } =
            latest(&client, base.clone(), "NeuralNomadsAI/CodeNomad", "8.0.0", "alpha").await.unwrap();
        let alpha_offer = alpha_offer.unwrap().expect("alpha offer expected");
        assert_eq!(alpha_offer["channel"], "alpha");
        assert_eq!(alpha_offer["version"], "9.0.0-alpha-20261129-08f1a3ea");
        assert_eq!(stable.as_ref().map(|(v, _)| v.as_str()), Some("8.0.0"));

        let Offers { update: preview_offer, .. } =
            latest(&client, base, "NeuralNomadsAI/CodeNomad", "8.0.0", "preview").await.unwrap();
        let preview_offer = preview_offer.unwrap().expect("preview offer expected");
        assert_eq!(preview_offer["channel"], "preview");
        assert_eq!(preview_offer["version"], "8.9.0-dev-20261128-aaaaaaaa");

        server.abort();
    }

    #[tokio::test]
    async fn rune_v_prefix_stripping_alpha_to_stable_offer_and_tauri_isolation() {
        assert_eq!(version("rune-v1.2.1"), "1.2.1");
        assert_eq!(version("rune-V1.2.1"), "1.2.1");
        assert!(compare_versions("rune-v1.2.1", "1.2.1-alpha-20261202-b4e646c6").is_gt());

        let tauri_latest = json!({
            "tag_name": "v1.3.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-03T12:00:00Z",
            "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0",
            "assets": [{"name": "latest.json"}]
        })
        .to_string();
        let with_rune_stable = json!([
            {
                "tag_name": "v1.3.0",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-12-03T12:00:00Z",
                "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0",
                "assets": [{"name": "latest.json"}]
            },
            {
                "tag_name": "rune-v1.2.1",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-12-03T10:00:00Z",
                "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/rune-v1.2.1",
                "assets": [{"name": "latest-rune.json"}]
            },
            {
                "tag_name": "v1.2.1-alpha-20261202-b4e646c6",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-12-02T10:00:00Z",
                "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1-alpha-20261202-b4e646c6",
                "assets": [{"name": "latest-rune.json"}]
            }
        ])
        .to_string();
        let tauri_only = json!([
            {
                "tag_name": "v1.2.1",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-12-03T10:00:00Z",
                "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1",
                "assets": [{"name": "latest.json"}]
            }
        ])
        .to_string();
        let installed_rune_tag = json!({
            "tag_name": "rune-v1.2.1",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-03T11:00:00Z",
            "assets": [{"name": "latest-rune.json"}]
        })
        .to_string();
        let installed_tauri_tag = json!({
            "tag_name": "v1.2.1",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-01T00:00:00Z",
            "assets": [{"name": "latest.json"}]
        })
        .to_string();
        let rune_older_alpha = json!([
            {
                "tag_name": "v1.2.1-alpha-20261202-b4e646c6",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-12-02T10:00:00Z",
                "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.2.1-alpha-20261202-b4e646c6",
                "assets": [{"name": "latest-rune.json"}]
            }
        ])
        .to_string();
        let tauri_preview = json!([
            {
                "tag_name": "v0.0.1-dev-fixture",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-12-02T10:00:00Z",
                "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v0.0.1-dev-fixture",
                "assets": [{"name": "latest.json"}]
            },
            {
                "tag_name": "v0.0.0",
                "draft": false,
                "prerelease": false,
                "published_at": "2026-12-01T10:00:00Z",
                "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v0.0.0",
                "assets": [{"name": "latest.json"}]
            }
        ])
        .to_string();

        let requests = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let req_log = requests.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                if let Some(target) = head.lines().next().and_then(|line| line.split_whitespace().nth(1)) {
                    req_log.lock().unwrap().push(target.to_owned());
                }
                let (status, body) = if head.contains("/repos/NeuralNomadsAI/RuneMix/releases/latest ") {
                    ("200 OK", tauri_latest.as_str())
                } else if head.contains("/repos/NeuralNomadsAI/RuneMix/releases?per_page=30 ") {
                    ("200 OK", with_rune_stable.as_str())
                } else if head.contains("/repos/NeuralNomadsAI/TauriOnly/releases?per_page=30 ") {
                    ("200 OK", tauri_only.as_str())
                } else if head.contains("/repos/NeuralNomadsAI/TagProbe/releases?per_page=30 ") {
                    ("200 OK", rune_older_alpha.as_str())
                } else if head.contains("/repos/NeuralNomadsAI/TagProbe/releases/tags/rune-v1.2.1 ") {
                    ("200 OK", installed_rune_tag.as_str())
                } else if head.contains("/repos/NeuralNomadsAI/TagProbe/releases/tags/v1.2.1 ") {
                    ("200 OK", installed_tauri_tag.as_str())
                } else if head.contains("/repos/NeuralNomadsAI/RateLimited/releases?per_page=30 ") {
                    ("200 OK", rune_older_alpha.as_str())
                } else if head.contains("/repos/NeuralNomadsAI/RateLimited/releases/tags/rune-v1.2.1 ") {
                    ("503 Service Unavailable", "{}")
                } else if head.contains("/repos/NeuralNomadsAI/RateLimited/releases/tags/v1.2.1 ") {
                    ("200 OK", installed_tauri_tag.as_str())
                } else if head.contains("/repos/NeuralNomadsAI/TauriTagLeak/releases?per_page=30 ") {
                    ("200 OK", rune_older_alpha.as_str())
                } else if head.contains("/repos/NeuralNomadsAI/TauriTagLeak/releases/tags/v1.2.1 ") {
                    ("200 OK", installed_tauri_tag.as_str())
                } else if head.contains("/repos/NeuralNomadsAI/PreviewParity/releases?per_page=30 ") {
                    ("200 OK", tauri_preview.as_str())
                } else {
                    ("404 Not Found", "{}")
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let base = Url::parse(&origin).unwrap();

        // Alpha user upgrades to Stable rune-v1.2.1 (marked rune: true), ignoring Tauri v1.3.0.
        let Offers { update: alpha_offer, stable_rune, .. } =
            latest(&client, base.clone(), "NeuralNomadsAI/RuneMix", "1.2.1-alpha-20261202-b4e646c6", "alpha")
                .await
                .unwrap();
        let alpha_offer = alpha_offer.unwrap().expect("rune-v1.2.1 offer expected for alpha user");
        assert_eq!(alpha_offer["version"], "1.2.1");
        assert_eq!(alpha_offer["tag"], "rune-v1.2.1");
        assert_eq!(alpha_offer["channel"], "stable");
        assert_eq!(alpha_offer["rune"], true);
        assert_eq!(stable_rune.as_ref().map(|v| &v["tag"]), Some(&json!("rune-v1.2.1")));

        // Alpha user never receives a Tauri-only v1.2.1 release without latest-rune.json.
        let Offers { update: tauri_offer, .. } =
            latest(&client, base.clone(), "NeuralNomadsAI/TauriOnly", "1.2.1-alpha-20261202-b4e646c6", "alpha")
                .await
                .unwrap();
        assert!(tauri_offer.unwrap().is_none(), "Tauri-only release without latest-rune.json must be ignored");

        // latest_stable_only discovers rune-v1.2.1 from /releases even when /releases/latest is Tauri v1.3.0,
        // while preserving Tauri v1.3.0 in `support`.
        let (stable_offer, support_stable) =
            latest_stable_only(&client, base.clone(), "NeuralNomadsAI/RuneMix", "1.2.0").await.unwrap();
        let stable_offer = stable_offer.expect("rune-v1.2.1 stable offer expected");
        assert_eq!(stable_offer["version"], "1.2.1");
        assert_eq!(stable_offer["tag"], "rune-v1.2.1");
        assert_eq!(stable_offer["channel"], "stable");
        assert_eq!(stable_offer["rune"], true);
        assert_eq!(support_stable.as_ref().map(|(v, _)| v.as_str()), Some("1.3.0"));

        // Installed stable Rune 1.2.1 probes tags/rune-v1.2.1 before tags/v1.2.1 so an older alpha is not offered.
        let Offers { update: probed_offer, .. } =
            latest(&client, base.clone(), "NeuralNomadsAI/TagProbe", "1.2.1", "alpha").await.unwrap();
        assert!(probed_offer.unwrap().is_none(), "tags/rune-v1.2.1 timestamp must beat older alpha");

        // Transient/rate-limit failure on tags/rune-v1.2.1 fails closed without probing tags/v1.2.1.
        requests.lock().unwrap().clear();
        let rate_limited = latest(&client, base.clone(), "NeuralNomadsAI/RateLimited", "1.2.1", "alpha").await;
        assert!(rate_limited.is_err(), "HTTP 503 on tags/rune-v1.2.1 must fail closed");
        let probed_paths = requests.lock().unwrap().clone();
        assert!(
            probed_paths.iter().any(|p| p == "/repos/NeuralNomadsAI/RateLimited/releases/tags/rune-v1.2.1"),
            "expected tags/rune-v1.2.1 probe: {probed_paths:?}"
        );
        assert!(
            !probed_paths.iter().any(|p| p == "/repos/NeuralNomadsAI/RateLimited/releases/tags/v1.2.1"),
            "must not probe tags/v1.2.1 after non-404 error: {probed_paths:?}"
        );

        // When tags/rune-v1.2.1 is 404 and tags/v1.2.1 is Tauri-only (no latest-rune.json),
        // alpha must not accept Tauri's earlier timestamp and falsely offer an older alpha.
        let Offers { update: leak_offer, .. } =
            latest(&client, base.clone(), "NeuralNomadsAI/TauriTagLeak", "1.2.1", "alpha").await.unwrap();
        assert!(leak_offer.unwrap().is_none(), "Tauri-only tags/v1.2.1 timestamp must not leak into alpha");

        // Preview feed with Tauri-only latest.json keeps exact Node parity (probes tags/v* only, never tags/rune-v*).
        requests.lock().unwrap().clear();
        let _ = latest(&client, base, "NeuralNomadsAI/PreviewParity", "0.1.0", "preview").await.unwrap();
        let preview_paths = requests.lock().unwrap().clone();
        assert_eq!(
            preview_paths,
            vec![
                "/repos/NeuralNomadsAI/PreviewParity/releases?per_page=30",
                "/repos/NeuralNomadsAI/PreviewParity/releases/tags/v0.1.0",
            ]
        );

        server.abort();
    }

    #[tokio::test]
    async fn latest_preserves_stable_rune_offer_from_latest_endpoint_and_falls_back_empty_html_url() {
        let list_payload = json!([
            {
                "tag_name": "v9.0.0-dev-20261208-aaaaaaaa",
                "draft": false,
                "prerelease": true,
                "published_at": "2026-12-08T01:00:00Z",
                "html_url": "",
                "assets": [{"name": "latest-rune.json"}]
            }
        ])
        .to_string();
        let latest_payload = json!({
            "tag_name": "v8.5.0",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-11-20T00:00:00Z",
            "html_url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v8.5.0",
            "assets": [{"name": "latest-rune.json"}]
        })
        .to_string();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://127.0.0.1:{}/", listener.local_addr().unwrap().port());
        let server = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]);
                let (status, body) = if head.contains("/releases?per_page=30 ") {
                    ("200 OK", list_payload.as_str())
                } else if head.contains("/releases/latest ") {
                    ("200 OK", latest_payload.as_str())
                } else {
                    ("404 Not Found", "{}")
                };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let client = Client::builder().no_proxy().build().unwrap();
        let base = Url::parse(&origin).unwrap();

        let Offers { update: preview_offer, stable, stable_rune, .. } =
            latest(&client, base, "NeuralNomadsAI/CodeNomad", "8.0.0", "preview").await.unwrap();
        let preview_offer = preview_offer.unwrap().expect("preview offer expected");
        assert_eq!(
            preview_offer["url"],
            "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v9.0.0-dev-20261208-aaaaaaaa"
        );
        assert_eq!(stable.as_ref().map(|(v, _)| v.as_str()), Some("8.5.0"));
        let stable_rune = stable_rune.expect("stable Rune offer from /releases/latest must be preserved");
        assert_eq!(stable_rune["version"], "8.5.0");
        assert_eq!(stable_rune["rune"], true);

        server.abort();
    }

    #[test]
    fn switching_to_stable_surfaces_cached_rune_offer_or_marks_stable_due_immediately() {
        let dir = crate::shared::test_dir("releases-set-feed");
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.yaml");
        std::fs::write(&config_path, "server:\n  updateFeed: alpha\n").unwrap();
        let settings = Settings::new(crate::settings::document::Location::resolve(config_path.to_str().unwrap()));
        let monitor = Monitor::new(&settings);

        // Before any fetch completes (and with none in flight), switching alpha -> stable marks stable_due
        // immediately instead of stalling for the 15-minute poll interval.
        monitor.set_feed("stable");
        {
            let state = monitor.state.lock().unwrap();
            assert_eq!(state.feed, "stable");
            assert!(state.stable_due);
            assert_eq!(state.update, Some(Value::Null));
        }

        // Once a fetch has populated latest_stable_rune, switching alpha -> stable surfaces runeUpdate
        // immediately without firing a redundant stable request.
        monitor.set_feed("alpha");
        let cached_offer = json!({
            "version": "1.2.1",
            "tag": "rune-v1.2.1",
            "channel": "stable",
            "rune": true,
            "url": "https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/rune-v1.2.1"
        });
        {
            let mut state = monitor.state.lock().unwrap();
            state.latest_stable_rune = Some(cached_offer.clone());
            state.stable_checked = true;
        }
        monitor.set_feed("stable");
        let (feed, update, rune_update, _) = monitor.snapshot();
        assert_eq!(feed, "stable");
        assert_eq!(update, Some(Value::Null));
        assert_eq!(rune_update, Some(cached_offer));
        assert!(!monitor.state.lock().unwrap().stable_due);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn update_feed_caches_config_stamp_and_reloads_on_external_changes() {
        let dir = crate::shared::test_dir("releases-config-stamp");
        std::fs::create_dir_all(&dir).unwrap();
        let config_path = dir.join("config.yaml");
        let settings = Settings::new(crate::settings::document::Location::resolve(config_path.to_str().unwrap()));
        let monitor = Monitor::new(&settings);
        let default_feed = crate::meta::resolve_update_feed(None, VERSION);
        assert_eq!(monitor.snapshot().0, default_feed);

        // Unchanged missing config hits the stamp cache without acquiring settings.write.
        {
            let _guard = settings.lock_write_for_test();
            monitor.update_feed(&settings);
        }
        assert_eq!(monitor.snapshot().0, default_feed);

        // Creating config.yaml externally invalidates Missing -> Present and reloads the feed.
        std::fs::write(&config_path, "server:\n  updateFeed: alpha\n").unwrap();
        monitor.update_feed(&settings);
        assert_eq!(monitor.snapshot().0, "alpha");
        {
            let _guard = settings.lock_write_for_test();
            monitor.update_feed(&settings);
        }

        // External edit changes length/mtime and reloads immediately.
        std::fs::write(&config_path, "server:\n  updateFeed: preview\n").unwrap();
        monitor.update_feed(&settings);
        assert_eq!(monitor.snapshot().0, "preview");

        // Internal commit recorded via record_feed stays cached on the next /api/meta read.
        std::fs::write(&config_path, "server:\n  updateFeed: stable\n").unwrap();
        monitor.record_feed("stable", &config_path);
        assert_eq!(monitor.snapshot().0, "stable");
        {
            let _guard = settings.lock_write_for_test();
            monitor.update_feed(&settings);
        }

        // Deleting config.yaml externally reverts to the default feed and caches Missing.
        std::fs::remove_file(&config_path).unwrap();
        monitor.update_feed(&settings);
        assert_eq!(monitor.snapshot().0, default_feed);
        {
            let _guard = settings.lock_write_for_test();
            monitor.update_feed(&settings);
        }

        let _ = std::fs::remove_dir_all(dir);
    }
}
