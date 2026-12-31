use std::time::{Duration, SystemTime};

use reqwest::{Client, Url};
use serde_json::{Value, json};

use super::version::{is_rune_stable_tag, listed, tag, timestamp, version};
use super::{OfferResult, REPO, USER_AGENT, compare_versions, counted, is_alpha};
use crate::release_sources::{self as free, preview_commit_time};

const MAX_RELEASE_PAGES: usize = 20;
const PAGE_SIZE: usize = 30;

/// The monitor's free download base, derived from its API base: the base itself when it is
/// an http fixture base, `https://github.com/` when https, None otherwise.
fn free_download_base(api_base: &Url) -> Option<Url> {
    match api_base.scheme() {
        "http" => Some(api_base.clone()),
        "https" => Some(Url::parse("https://github.com/").ok()?),
        _ => None,
    }
}

/// Forks and fixtures are not counted.
fn take_check(api_base: &Url, repo: &str, feed: &str) -> Option<Url> {
    (api_base.host_str() == Some("api.github.com") && repo == REPO).then(|| counted::take_check(feed)).flatten()
}

/// Fetch failure, carrying the rate-limit reset hint when GitHub answered 403 or 429.
#[derive(Debug, Default, Clone)]
pub(super) struct FetchError {
    /// How long to wait before the next attempt (from `Retry-After` seconds or
    /// `x-ratelimit-reset` epoch seconds, clamped to ≥ 0).
    pub(super) wait: Option<Duration>,
}

/// The rate-limit reset hint of a 403 or 429 response: `Retry-After` seconds (preferred) or
/// `x-ratelimit-reset` epoch seconds (clamped to ≥ 0). None on anything else.
fn rate_limited_wait(response: &reqwest::Response) -> Option<Duration> {
    if !matches!(response.status(), reqwest::StatusCode::FORBIDDEN | reqwest::StatusCode::TOO_MANY_REQUESTS) {
        return None;
    }
    let seconds = |name: &'static str| {
        response
            .headers()
            .get(name)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.trim().parse::<u64>().ok())
    };
    if let Some(wait) = seconds("retry-after") {
        return Some(Duration::from_secs(wait));
    }
    let reset = seconds("x-ratelimit-reset")?;
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs();
    Some(Duration::from_secs(reset.saturating_sub(now)))
}

async fn get(client: &Client, url: Url, bytes: usize) -> Result<Value, FetchError> {
    let response = client
        .get(url)
        .header("accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| FetchError::default())?;
    let wait = rate_limited_wait(&response);
    let response = response.error_for_status().map_err(|_| FetchError { wait })?;
    crate::opencode::read_json(response, bytes).await.map_err(|_| FetchError { wait: None })
}

async fn get_optional(client: &Client, url: Url, bytes: usize) -> Result<Option<Value>, FetchError> {
    let response = client
        .get(url)
        .header("accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|_| FetchError::default())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let wait = rate_limited_wait(&response);
    let response = response.error_for_status().map_err(|_| FetchError { wait })?;
    crate::opencode::read_json(response, bytes).await.map(Some).map_err(|_| FetchError { wait: None })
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

async fn latest_stable_endpoint_release(
    client: &Client,
    mut base: Url,
    repo: &str,
) -> Result<Option<Value>, FetchError> {
    base.path_segments_mut()
        .map_err(|_| FetchError::default())?
        .clear()
        .push("repos")
        .extend(repo.split('/'))
        .extend(["releases", "latest"]);
    get_optional(client, base, 2 << 20).await
}

/// Evaluates the free `releases/latest` stable tag against `installed`.
/// Returns `Some(offer)` when decided (`Some(None)` = up to date), or `None` to fall back to
/// the API (non-stable tag, missing manifest, or missing/unparseable `Last-Modified` on a
/// preview install).
async fn free_stable_rune_offer(
    free: &free::FreeSources,
    repo: &str,
    tag: &str,
    installed: &str,
) -> Option<Option<Value>> {
    if !is_rune_stable_tag(tag) {
        return None;
    }
    let newest = version(tag);
    let current = version(installed);
    if current.is_empty() || newest == current || !compare_versions(newest, installed).is_gt() {
        return Some(None);
    }
    let last_modified = free.probe_asset(repo, tag, "latest-rune.json").await?;
    if let Some(built) = preview_commit_time(installed) {
        let Some(modified) = last_modified else {
            return None;
        };
        if modified < built {
            return Some(None);
        }
    }
    let release = json!({
        "tag_name": tag, "draft": false, "prerelease": false,
        "assets": [{"name": "latest-rune.json"}]
    });
    Some(Some(build_offer(&release, repo, newest, tag)))
}

pub(super) async fn latest_stable_only(
    client: &Client,
    base: Url,
    repo: &str,
    installed: &str,
) -> Result<(Option<Value>, Option<(String, String)>), FetchError> {
    // Free path first (spec Stage 1): zero api.github.com requests on the happy path; every
    // miss falls back silently to the API walk below.
    if let Some(download) = free_download_base(&base)
        && let Ok(free) = free::FreeSources::new(download, &USER_AGENT)
        && let Some(tag) = counted::stable_tag(&free, take_check(&base, repo, "stable"), repo).await
        && let Some(rune_offer) = free_stable_rune_offer(&free, repo, &tag, installed).await
    {
        let release = json!({"tag_name": tag, "draft": false, "prerelease": false});
        return Ok((rune_offer, stable_release(&release, repo)));
    }
    let mut stable = None;
    if let Ok(Some(release)) = latest_stable_endpoint_release(client, base.clone(), repo).await {
        stable = stable_release(&release, repo);
        if is_rune_stable_tag(tag(&release)) && has_asset(&release, "latest-rune.json") {
            return Ok((stable_rune_offer(&release, repo, installed), stable));
        }
    }
    let mut list_url = base;
    list_url
        .path_segments_mut()
        .map_err(|_| FetchError::default())?
        .clear()
        .push("repos")
        .extend(repo.split('/'))
        .push("releases");
    list_url.query_pairs_mut().append_pair("per_page", &PAGE_SIZE.to_string());
    match get(client, list_url, 16 << 20).await {
        Ok(page) => {
            let list = page.as_array().map(Vec::as_slice).unwrap_or_default();
            let offer = select_latest(list, "stable").and_then(|r| stable_rune_offer(r, repo, installed));
            Ok((offer, stable.or_else(|| stable_from_list(list, repo))))
        }
        Err(_) if stable.is_some() => Ok((None, stable)),
        Err(err) => Err(err),
    }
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
    // The release notes stay out: every client reads the offer in `/api/meta`, with a size limit.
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
    if let Some(built) = preview_commit_time(installed) {
        let published = timestamp(release);
        if published == 0 || published < built.as_millisecond() {
            return None;
        }
    }
    Some(build_offer(release, repo, newest, newest_tag))
}

fn newest_matching(list: &[Value], predicate: impl Fn(&Value) -> bool) -> Option<&Value> {
    list.iter()
        .filter(|r| listed(r) && predicate(r))
        .reduce(|best, r| if timestamp(r) > timestamp(best) { r } else { best })
}

pub(super) fn select_latest<'a>(list: &'a [Value], feed: &str) -> Option<&'a Value> {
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

pub(super) struct Offers {
    pub(super) update: OfferResult,
    pub(super) rune_update: OfferResult,
    pub(super) stable: Option<(String, String)>,
    pub(super) stable_rune: Option<Value>,
    /// Rate-limit reset hint captured from a non-fatal by-tag probe failure (the offers stay
    /// `Err(())`, keeping the previous state) so the monitor's next poll waits for the reset.
    pub(super) wait: Option<Duration>,
}

/// The per-page reduction shared by the `releases.atom` walk and the API page loop of `latest()`.
struct Walk {
    primary: Option<Value>,
    compatible: Option<Value>,
    known: Option<i64>,
    known_rune: Option<i64>,
    stable: Option<(String, String)>,
    stable_rune: Option<Value>,
}

impl Walk {
    fn reduce_page(&mut self, list: &[Value], repo: &str, installed: &str, feed: &str) {
        self.stable = self.stable.take().or_else(|| stable_from_list(list, repo));
        self.stable_rune = self
            .stable_rune
            .take()
            .or_else(|| select_latest(list, "stable").and_then(|r| stable_rune_offer(r, repo, installed)));
        let current = version(installed);
        for release in list.iter().filter(|r| listed(r) && version(tag(r)) == current) {
            // A missing or unparseable published_at is no baseline at all: timestamp()
            // reports 0 there, and a Some(0) would skip the by-tag probes and offer any
            // candidate (`timestamp > 0` always holds). Skip the insertion so the probes
            // fire exactly as on the free path.
            let stamp = timestamp(release);
            if stamp == 0 {
                continue;
            }
            self.known.get_or_insert(stamp);
            if has_asset(release, "latest-rune.json") {
                self.known_rune.get_or_insert(stamp);
            }
        }
        // A legacy-only Preview ends just the legacy scan. Keep only the first candidate per client.
        self.primary = self.primary.take().or_else(|| select_latest(list, feed).cloned());
        if self.primary.as_ref().is_some_and(|r| has_asset(r, "latest-rune.json")) {
            // The loop breaks here, before its compatible scan: a manifest-bearing primary means
            // the rune candidate IS the primary, and `compatible` stays unset.
            return;
        }
        if feed == "preview" {
            self.compatible = newest_matching(list, |r| !is_alpha(tag(r)) && has_asset(r, "latest-rune.json")).cloned();
        }
    }
}

/// The free-path channel walk over the atom entries (§3): probe channel-eligible entries
/// newest-first and synthesize API-shaped release values lazily so the shared reduction in
/// `latest()` runs unchanged. The whole walk's probe spend is bounded by `budget`: once the
/// walk's cumulative elapsed time exceeds it, no further entries are probed (the remaining
/// entries are still listed, probe-less, and cannot match a channel predicate), and the
/// walk either finishes on the match it already gathered or misses to the API page loop.
/// Alpha-tagged entries on preview are never probed (the channel predicate refuses them
/// regardless of assets). The walk stops at the first rune-manifest match — the reduction's
/// primary-with-manifest break, or its compatible break behind a legacy-only match — and
/// runs to the feed end otherwise. A channel match must be selectable, i.e. listed with a
/// valid publication timestamp, and a preview legacy-only match decides nothing by itself
/// (the API page loop keeps paging for the rune offer such a match would strand), so only
/// a rune-manifest entry whose <updated> parses completes the free walk; anything else is
/// a miss and the API loop runs.
pub(super) async fn walk_atom_entries(
    free: &free::FreeSources,
    entries: &[free::AtomEntry],
    repo: &str,
    feed: &str,
    budget: Duration,
) -> (Vec<Value>, bool) {
    let deadline = free::ProbeDeadline::new(budget);
    let mut list = Vec::with_capacity(entries.len());
    let mut stopped = false;
    let mut matched = false;
    for entry in entries.iter() {
        let mut assets: Vec<&str> = Vec::new();
        if !stopped && !deadline.expired() && (feed != "preview" || !is_alpha(&entry.tag)) {
            if free.asset_exists(repo, &entry.tag, "latest-rune.json").await {
                assets.push("latest-rune.json");
            } else if feed == "preview" && free.asset_exists(repo, &entry.tag, "latest.json").await {
                assets.push("latest.json");
            }
        }
        let stamp_parses =
            entry.updated.as_deref().and_then(|updated| updated.parse::<jiff::Timestamp>().ok()).is_some();
        matched |= assets.as_slice() == ["latest-rune.json"] && stamp_parses;
        list.push(json!({
            "tag_name": entry.tag,
            "draft": false,
            "prerelease": !is_rune_stable_tag(&entry.tag),
            "published_at": entry.updated,
            "assets": assets.iter().map(|name| json!({ "name": name })).collect::<Vec<_>>(),
        }));
        if assets.as_slice() == ["latest-rune.json"] {
            stopped = true;
        }
    }
    (list, matched)
}

pub(super) async fn latest(
    client: &Client,
    mut base: Url,
    repo: &str,
    installed: &str,
    feed: &str,
) -> Result<Offers, FetchError> {
    let origin = base.clone();
    base.path_segments_mut()
        .map_err(|_| FetchError::default())?
        .clear()
        .push("repos")
        .extend(repo.split('/'))
        .push("releases");
    let current = version(installed);
    let mut walk =
        Walk { primary: None, compatible: None, known: None, known_rune: None, stable: None, stable_rune: None };
    let mut rune_update = Ok(None);
    // Free branch (spec Stage 2): the releases.atom walk costs zero api.github.com requests on
    // the happy path. A walk with no probe-complete channel match is a whole-branch miss and the
    // API page loop below runs exactly as before.
    if let Some(download) = free_download_base(&origin)
        && let Ok(free) = free::FreeSources::new(download, &USER_AGENT)
        && let Some(entries) = free.atom_feed(repo).await
    {
        let mut free_walk =
            Walk { primary: None, compatible: None, known: None, known_rune: None, stable: None, stable_rune: None };
        // Stable side outputs (§6) ride the Stage-1 free path instead of the feed walk.
        // Preserve a decided rejection so `reduce_page` cannot replace it from `releases.atom`.
        let free_stable_rune = if let Some(stable_tag) =
            counted::stable_tag(&free, take_check(&origin, repo, feed), repo).await
            && let Some(rune_offer) = free_stable_rune_offer(&free, repo, &stable_tag, installed).await
        {
            let release = json!({"tag_name": stable_tag, "draft": false, "prerelease": false});
            free_walk.stable = stable_release(&release, repo);
            free_walk.stable_rune = rune_offer.clone();
            Some(rune_offer)
        } else {
            None
        };
        // Installed-tag baselines (§5) run after the reduction and override it: `known` is
        // the entry's parsed <updated> (None when unparseable, matching the reduction's
        // zero-stamp skip), and `known_rune` additionally requires the manifest probe,
        // clearing whatever the reduction gathered from synthesized entries.
        let installed_entry = entries.iter().find(|entry| version(&entry.tag) == current);
        let (list, matched) = walk_atom_entries(&free, &entries, repo, feed, free::WALK_PROBE_BUDGET).await;
        if matched {
            // The walked feed is the page list; the same reduction as the API loop applies.
            free_walk.reduce_page(&list, repo, installed, feed);
            if let Some(offer) = free_stable_rune {
                free_walk.stable_rune = offer;
            } else if preview_commit_time(installed).is_some() {
                // The feed cannot date a stable release: let `finish_offers` ask the API.
                free_walk.stable = None;
                free_walk.stable_rune = None;
            }
            if let Some(entry) = installed_entry {
                let installed_at = entry
                    .updated
                    .as_deref()
                    .and_then(|updated| updated.parse::<jiff::Timestamp>().ok())
                    .map(jiff::Timestamp::as_millisecond);
                free_walk.known = installed_at;
                free_walk.known_rune =
                    if installed_at.is_some() && free.asset_exists(repo, &entry.tag, "latest-rune.json").await {
                        installed_at
                    } else {
                        None
                    };
            }
            walk = free_walk;
            return finish_offers(client, base, origin, repo, installed, feed, walk, rune_update).await;
        }
    }
    // API page loop (the fallback branch): each fetched page runs through the same reduction.
    for page in 1..=MAX_RELEASE_PAGES {
        let mut url = base.clone();
        url.query_pairs_mut().append_pair("per_page", &PAGE_SIZE.to_string());
        if page > 1 {
            url.query_pairs_mut().append_pair("page", &page.to_string());
        }
        let fetched = get(client, url, 16 << 20).await;
        let Ok(Value::Array(list)) = fetched else {
            if walk.primary.is_none() {
                // A rate-limit hint only exists on a true transport/status error; a 200 with a
                // non-array body is a plain failure.
                return Err(fetched.err().unwrap_or_default());
            }
            rune_update = Err(());
            break;
        };
        walk.reduce_page(&list, repo, installed, feed);
        if walk.primary.as_ref().is_some_and(|r| has_asset(r, "latest-rune.json")) {
            break;
        }
        if walk.compatible.is_some() || list.len() < PAGE_SIZE {
            break;
        }
    }
    finish_offers(client, base, origin, repo, installed, feed, walk, rune_update).await
}

/// The shared tail of `latest()`: the stable-endpoint fill, then the by-tag probes and the offer
/// decisions over the walked state. The by-tag probes carry their `FetchError` out: a failed
/// probe behind a rune-manifest primary is fatal (the error, with its rate-limit reset hint, ends
/// the cycle), while the compatible and legacy branches stay non-fatal — the offers become
/// `Err(())`, which keeps the monitor's previous values — and surface the hint through
/// `Offers::wait` so the next poll waits for the reset instead of the fixed interval.
async fn finish_offers(
    client: &Client,
    base: Url,
    origin: Url,
    repo: &str,
    installed: &str,
    feed: &str,
    mut walk: Walk,
    rune_update: OfferResult,
) -> Result<Offers, FetchError> {
    if walk.stable.is_none()
        && crate::bench::releases_fixture().is_none()
        && let Ok(Some(release)) = latest_stable_endpoint_release(client, origin, repo).await
    {
        walk.stable = stable_release(&release, repo);
        if walk.stable_rune.is_none() {
            walk.stable_rune = stable_rune_offer(&release, repo, installed);
        }
    }
    let mut offers =
        Offers { update: Ok(None), rune_update, stable: walk.stable, stable_rune: walk.stable_rune, wait: None };
    let Some(latest) = walk.primary else { return Ok(offers) };
    let (known, known_rune) = (walk.known, walk.known_rune);
    let current = version(installed);
    let probe = async |prefix: &str| -> Result<Option<i64>, FetchError> {
        let mut url = base.clone();
        url.path_segments_mut().map_err(|_| FetchError::default())?.extend(["tags", &format!("{prefix}{current}")]);
        get_optional(client, url, 2 << 20).await.map(|response| {
            response
                .filter(|r| {
                    listed(r) && version(tag(r)) == current && (feed != "alpha" || has_asset(r, "latest-rune.json"))
                })
                .map(|r| timestamp(&r))
                .filter(|&ts| ts != 0)
        })
    };
    // Both clients can need the same exact tag when the installed release is off the page.
    let v_tag = tokio::sync::OnceCell::new();
    let offer = async |release: &Value| -> Result<Option<Value>, FetchError> {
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
            baseline = v_tag.get_or_init(|| probe("v")).await.clone()?;
        }
        let published = timestamp(release);
        let newer = baseline.map_or_else(
            || {
                compare_versions(newest, installed).is_gt()
                    && preview_commit_time(installed).is_none_or(|built| published >= built.as_millisecond())
            },
            |ts| published > ts,
        );
        Ok(newer.then(|| build_offer(release, repo, newest, newest_tag)))
    };
    if let Some(rune) = walk.compatible {
        let (latest_offer, rune_offer) = tokio::join!(offer(&latest), offer(&rune));
        offers.wait = latest_offer.as_ref().err().or_else(|| rune_offer.as_ref().err()).and_then(|err| err.wait);
        offers.update = latest_offer.map_err(|_| ());
        offers.rune_update = rune_offer.map_err(|_| ());
    } else if has_asset(&latest, "latest-rune.json") {
        offers.update = Ok(offer(&latest).await?);
    } else {
        let legacy_offer = offer(&latest).await;
        offers.wait = legacy_offer.as_ref().err().and_then(|err| err.wait);
        offers.update = legacy_offer.map_err(|_| ());
    }
    Ok(offers)
}
