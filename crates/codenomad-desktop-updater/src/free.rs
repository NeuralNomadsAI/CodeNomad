//! API-free release discovery: the stable feed's `releases/latest` redirect, the preview and
//! alpha feeds' `releases.atom` walk, and status-only release-asset probes. The signed
//! manifest stays the verification authority; this module only decides which release the
//! existing verified paths should fetch.

use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use semver::Version;
use url::Url;

use super::{
    GithubRelease, RUNE_MANIFEST_FILENAME, UpdateError, UpdateFeed,
    free_atom::{atom_release, fetch_atom},
    github::{
        DEFAULT_GITHUB_API_BASE, DEFAULT_GITHUB_REPOSITORY, DiscoveredRelease, ReleaseAssetFilter,
        discovered_release, fetch_installed_by_tag, finish_discovery,
    },
    manifest::{
        ReleaseCandidate, android_apk_names, ios_ipa_name, is_alpha_label, is_valid_utc_timestamp,
        preview_commit_time, validate_update_url,
    },
};

/// Free-path request budgets, independent of the API client timeouts.
const FREE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Total per-request budget for free-source requests.
const FREE_TOTAL_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum followed redirects; every hop is validated.
const FREE_MAX_REDIRECTS: usize = 5;
/// Aggregate probe budget of the releases.atom walk: once the walk's cumulative elapsed
/// time exceeds it, no further entries are probed (the walk uses the match it gathered or
/// misses to the API page walk). Bounds a feed of unresponsive probe routes to ~25 s.
pub(crate) const WALK_PROBE_BUDGET: Duration = Duration::from_secs(25);

/// Cumulative deadline for an atom walk's probe spend: consult before an entry's probes.
/// Once expired it stays expired for the rest of the walk.
pub(crate) struct ProbeDeadline {
    start: std::time::Instant,
    budget: Duration,
}

impl ProbeDeadline {
    pub(crate) fn new(budget: Duration) -> Self {
        Self {
            start: std::time::Instant::now(),
            budget,
        }
    }

    pub(crate) fn expired(&self) -> bool {
        self.start.elapsed() >= self.budget
    }
}

/// Production free-source origin: the non-API host serving releases and their assets.
const GITHUB_RELEASES_ORIGIN: &str = "https://github.com";

/// Answers like GitHub's `releases/latest`, and counts the versions in use without identifying
/// anyone. Asked at most once a day per run, which also keeps it within its free request quota.
const UPDATE_CHECK_URL: &str = "https://updates.neuralnomadsai.org/releases/latest";
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
static UPDATE_CHECKED: Mutex<Option<Instant>> = Mutex::new(None);

/// The counted check, when one is due for the official repository. Taking it spends the day, even
/// if the service does not answer.
fn take_update_check(api_base: &Url, owner: &str, repo: &str, version: &str) -> Option<Url> {
    let official = api_base.as_str().trim_end_matches('/') == DEFAULT_GITHUB_API_BASE
        && format!("{owner}/{repo}") == DEFAULT_GITHUB_REPOSITORY;
    let mut last = UPDATE_CHECKED.lock().unwrap();
    if !official || last.is_some_and(|at| at.elapsed() < UPDATE_CHECK_INTERVAL) {
        return None;
    }
    *last = Some(Instant::now());
    Url::parse_with_params(
        UPDATE_CHECK_URL,
        [
            ("client", "rune-updater"),
            ("v", version.trim()),
            ("feed", UpdateFeed::Stable.as_str()),
            ("os", std::env::consts::OS),
        ],
    )
    .ok()
}

/// The newest stable tag, from the counted check when one is due, else from GitHub. Both must
/// land on this repository's release page.
pub(crate) async fn latest_tag(
    client: &reqwest::Client,
    check: Option<Url>,
    free_origin: &Url,
    owner: &str,
    repo: &str,
    allow_loopback_http: bool,
) -> Option<String> {
    let read = async |url: Url| {
        let response = client.get(url).send().await.ok()?;
        // The redirect's final URL is the signal only on a 2xx landing: an error page landing is
        // no tag at all (the monitor's stable check does the same).
        if !response.status().is_success() {
            return None;
        }
        validate_latest_target(
            response.url(),
            free_origin,
            owner,
            repo,
            allow_loopback_http,
        )
    };
    if let Some(check) = check
        && let Some(tag) = read(check).await
    {
        return Some(tag);
    }
    read(free_url(free_origin, &[owner, repo, "releases", "latest"])?).await
}

/// Outcome of the API-free discovery attempt.
pub(crate) enum FreeDiscovery {
    /// A complete, gated free-path candidate.
    Candidate(DiscoveredRelease),
    /// The free path proved the installed build is current (no API fallback, no quota burn).
    UpToDate,
    /// Any free-path miss (404, invalid redirect, transport, parse, incomplete probes).
    Miss,
}

/// Tries API-free discovery ahead of the GitHub API page walk. Stable follows the
/// `releases/latest` redirect; preview and alpha walk `releases.atom` with their aggregate
/// probe spend bounded by `probe_budget`. Every miss silently falls back to the existing
/// API path.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn discover(
    client: &reqwest::Client,
    api_base: &Url,
    owner: &str,
    repo: &str,
    current_version: &str,
    current_semver: &Version,
    feed: UpdateFeed,
    allow_loopback_http: bool,
    filter: ReleaseAssetFilter,
    probe_budget: Duration,
) -> FreeDiscovery {
    let Ok(free_client) = build_free_http_client(allow_loopback_http, current_version) else {
        return FreeDiscovery::Miss;
    };
    let free_origin = if api_base.scheme() == "http" {
        // Loopback fixtures serve the free endpoints on the API base origin itself.
        api_base.clone()
    } else {
        Url::parse(GITHUB_RELEASES_ORIGIN).expect("static https releases origin")
    };
    match feed {
        UpdateFeed::Stable => {
            discover_stable(
                &free_client,
                &free_origin,
                api_base,
                owner,
                repo,
                current_version,
                current_semver,
                allow_loopback_http,
                filter,
            )
            .await
        }
        UpdateFeed::Preview | UpdateFeed::Alpha => {
            discover_atom(
                &free_client,
                client,
                &free_origin,
                api_base,
                owner,
                repo,
                current_version,
                current_semver,
                feed,
                allow_loopback_http,
                filter,
                probe_budget,
            )
            .await
        }
    }
}

/// Stable arm: the `releases/latest` redirect target is the newest stable candidate; the
/// strictly-newer gate and asset probes decide between an offer and a miss.
#[allow(clippy::too_many_arguments)]
async fn discover_stable(
    free_client: &reqwest::Client,
    free_origin: &Url,
    api_base: &Url,
    owner: &str,
    repo: &str,
    current_version: &str,
    current_semver: &Version,
    allow_loopback_http: bool,
    filter: ReleaseAssetFilter,
) -> FreeDiscovery {
    let Some(tag) = latest_tag(
        free_client,
        take_update_check(api_base, owner, repo, current_version),
        free_origin,
        owner,
        repo,
        allow_loopback_http,
    )
    .await
    else {
        return FreeDiscovery::Miss;
    };
    let Some(version) = tag_version(&tag) else {
        return FreeDiscovery::Miss;
    };
    let Ok(next_semver) = Version::parse(&version) else {
        return FreeDiscovery::Miss;
    };
    if !next_semver.pre.is_empty() {
        // `releases/latest` only serves the stable channel; a prerelease-shaped tag misses.
        return FreeDiscovery::Miss;
    }
    if !next_semver.cmp_precedence(current_semver).is_gt() {
        // Strictly-newer gate: the installed build is current, so no offer and no API walk.
        return FreeDiscovery::UpToDate;
    }

    let download = |filename: &str| {
        free_url(
            free_origin,
            &[owner, repo, "releases", "download", &tag, filename],
        )
    };
    let (present, last_modified) =
        probe_last_modified(download(RUNE_MANIFEST_FILENAME), free_client).await;
    if !present {
        return FreeDiscovery::Miss;
    }
    if let Some(built_at) = preview_commit_time(current_version) {
        let Some(modified_at) = last_modified else {
            return FreeDiscovery::Miss;
        };
        if modified_at < built_at {
            return FreeDiscovery::UpToDate;
        }
    }
    match filter {
        ReleaseAssetFilter::Any => {}
        ReleaseAssetFilter::AndroidApk => {
            let [primary, legacy] = android_apk_names(&version);
            let apk_present = probe(download(&primary), free_client).await
                || probe(download(&legacy), free_client).await;
            let signature_present = probe(
                download(&format!("{RUNE_MANIFEST_FILENAME}.sig")),
                free_client,
            )
            .await;
            if !apk_present || !signature_present {
                // Incomplete release: the API page walk reproduces today's
                // skip-to-the-older-complete-release behavior.
                return FreeDiscovery::Miss;
            }
        }
        ReleaseAssetFilter::IosIpa => {
            if !probe(download(&ios_ipa_name(&version)), free_client).await {
                return FreeDiscovery::Miss;
            }
        }
    }

    let candidate = ReleaseCandidate {
        tag,
        version,
        preview_ordering: None,
    };
    let repository = format!("{owner}/{repo}");
    match discovered_release(
        candidate,
        api_base,
        owner,
        repo,
        &repository,
        allow_loopback_http,
    ) {
        Ok(found) => FreeDiscovery::Candidate(found),
        Err(_) => FreeDiscovery::Miss,
    }
}

/// Preview and alpha arm: parses the `releases.atom` feed and walks its entries newest-first,
/// probing assets until one complete channel match becomes the candidate record, with the
/// walk's aggregate probe spend bounded by `probe_budget` (past it no further entries are
/// probed; the walk uses the match it gathered or misses to the API path). Selection and
/// the strictly-newer gate stay single-sourced through `github::finish_discovery`.
#[allow(clippy::too_many_arguments)]
async fn discover_atom(
    free_client: &reqwest::Client,
    client: &reqwest::Client,
    free_origin: &Url,
    api_base: &Url,
    owner: &str,
    repo: &str,
    current_version: &str,
    current_semver: &Version,
    feed: UpdateFeed,
    allow_loopback_http: bool,
    filter: ReleaseAssetFilter,
    probe_budget: Duration,
) -> FreeDiscovery {
    let deadline = ProbeDeadline::new(probe_budget);
    let Some(atom_url) = free_url(free_origin, &[owner, repo, "releases.atom"]) else {
        return FreeDiscovery::Miss;
    };
    let Some(entries) = fetch_atom(free_client, atom_url).await else {
        return FreeDiscovery::Miss;
    };

    let download = |tag: &str, filename: &str| {
        free_url(
            free_origin,
            &[owner, repo, "releases", "download", tag, filename],
        )
    };

    // Channel walk, newest-first: alpha accepts any listed entry, preview refuses
    // alpha-tagged ones. A match must be selectable (listed with a valid publication
    // timestamp), serve the manifest probe, and match `filter` (exact APK + signature on
    // Android, unsigned IPA on iOS); incomplete entries are skipped so mobile keeps scanning.
    let mut record = None;
    for entry in &entries {
        if deadline.expired() {
            break;
        }
        if feed == UpdateFeed::Preview && is_alpha_label(&entry.tag) {
            continue;
        }
        let Some(release) = atom_release(entry) else {
            continue;
        };
        if !release.is_listed() {
            continue;
        }
        if !probe(download(&entry.tag, RUNE_MANIFEST_FILENAME), free_client).await {
            continue;
        }
        match filter {
            ReleaseAssetFilter::Any => {}
            ReleaseAssetFilter::AndroidApk => {
                let Some(version) = release.version() else {
                    continue;
                };
                let [primary, legacy] = android_apk_names(version);
                let apk_present = probe(download(&entry.tag, &primary), free_client).await
                    || probe(download(&entry.tag, &legacy), free_client).await;
                let signature_present = probe(
                    download(&entry.tag, &format!("{RUNE_MANIFEST_FILENAME}.sig")),
                    free_client,
                )
                .await;
                if !apk_present || !signature_present {
                    continue;
                }
            }
            ReleaseAssetFilter::IosIpa => {
                let Some(version) = release.version() else {
                    continue;
                };
                if !probe(download(&entry.tag, &ios_ipa_name(version)), free_client).await {
                    continue;
                }
            }
        }
        record = Some(release);
        break;
    }
    let Some(record) = record else {
        return FreeDiscovery::Miss;
    };

    // Installed baseline: the feed's entry for the installed build (with a probed manifest),
    // else the by-tag API probe on the shared client.
    let mut installed = None;
    for entry in &entries {
        if deadline.expired() {
            break;
        }
        let Some(release) = atom_release(entry) else {
            continue;
        };
        if !release.is_installed(current_version) {
            continue;
        }
        if !probe(download(&entry.tag, RUNE_MANIFEST_FILENAME), free_client).await {
            continue;
        }
        installed = Some(release);
        break;
    }
    let installed = match installed {
        Some(release) => Some(release),
        None => match fetch_installed_by_tag(
            client,
            api_base,
            owner,
            repo,
            current_version,
            current_semver,
        )
        .await
        {
            Ok(release) => release,
            Err(_) => return FreeDiscovery::Miss,
        },
    };

    let repository = format!("{owner}/{repo}");
    match finish_discovery(
        &[record],
        installed.as_ref(),
        current_version,
        current_semver,
        feed,
        api_base,
        owner,
        repo,
        &repository,
        allow_loopback_http,
    ) {
        Ok(Some(found)) => FreeDiscovery::Candidate(found),
        Ok(None) => FreeDiscovery::UpToDate,
        Err(_) => FreeDiscovery::Miss,
    }
}

/// Builds the free-source HTTP client: short budgets, a user agent, and redirects that are
/// validated per hop with the same fail-closed URL policy as the download client.
fn build_free_http_client(
    allow_loopback_http: bool,
    current_version: &str,
) -> Result<reqwest::Client, UpdateError> {
    let policy = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() >= FREE_MAX_REDIRECTS {
            return attempt.error("too many HTTP redirects");
        }
        match validate_update_url(attempt.url().as_str(), allow_loopback_http) {
            Ok(_) => attempt.follow(),
            Err(err) => attempt.error(err.to_string()),
        }
    });
    let user_agent = format!("CodeNomad-Rune-Updater/{}", current_version.trim());
    let mut builder = reqwest::Client::builder()
        .connect_timeout(FREE_CONNECT_TIMEOUT)
        .timeout(FREE_TOTAL_TIMEOUT)
        .redirect(policy)
        .user_agent(user_agent);
    if allow_loopback_http {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|err| UpdateError::Http {
        reason: format!("failed to construct HTTP client: {err}"),
    })
}

/// Pins the `releases/latest` redirect target: validated scheme, the free origin's host and
/// port, and the exact `/{owner}/{repo}/releases/tag/{tag}` path (query/fragment ignored).
/// Percent-escaped tags are refused: rune tags never need escaping and an escaped tag would
/// not round-trip into the asset URLs built from it.
fn validate_latest_target(
    url: &Url,
    free_origin: &Url,
    owner: &str,
    repo: &str,
    allow_loopback_http: bool,
) -> Option<String> {
    if validate_update_url(url.as_str(), allow_loopback_http).is_err() {
        return None;
    }
    if url.scheme() != free_origin.scheme()
        || url.host_str() != free_origin.host_str()
        || url.port() != free_origin.port()
    {
        return None;
    }
    let segments: Vec<&str> = url.path_segments()?.collect();
    if segments.len() != 5
        || segments[0] != owner
        || segments[1] != repo
        || segments[2] != "releases"
        || segments[3] != "tag"
        || segments[4].is_empty()
    {
        return None;
    }
    if segments[4].contains('%') {
        return None;
    }
    Some(segments[4].to_string())
}

/// Applies the shared `GithubRelease` tag→version rule (`rune-v`/`v` prefix strip).
pub(crate) fn tag_version(tag: &str) -> Option<String> {
    GithubRelease {
        tag_name: tag.to_string(),
        draft: false,
        prerelease: false,
        published_at: None,
        asset_names: Vec::new(),
    }
    .version()
    .map(str::to_string)
}

/// Builds a path-joined URL on `base`, dropping any query or fragment.
fn free_url(base: &Url, segments: &[&str]) -> Option<Url> {
    let mut url = base.clone();
    url.set_query(None);
    url.set_fragment(None);
    {
        let mut path = url.path_segments_mut().ok()?;
        path.clear();
        for segment in segments {
            path.push(segment);
        }
    }
    Some(url)
}

/// Converts an IMF-fixdate HTTP header (`Sat, 26 Dec 2026 14:00:53 GMT`) to
/// `YYYY-MM-DDTHH:MM:SSZ`.
fn http_date_to_utc(raw: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let mut parts = raw.trim().split_ascii_whitespace();
    parts.next()?.strip_suffix(',')?;
    let day = parts.next()?;
    let month_name = parts.next()?;
    let month = MONTHS.iter().position(|m| *m == month_name)? + 1;
    let year = parts.next()?;
    let time = parts.next()?;
    if parts.next()? != "GMT" || parts.next().is_some() {
        return None;
    }
    let stamp = format!("{year}-{month:02}-{day}T{time}Z");
    is_valid_utc_timestamp(&stamp).then_some(stamp)
}

/// GETs a probe URL, returning `(is_2xx, parsed Last-Modified)` while dropping the body unread.
async fn probe_last_modified(url: Option<Url>, client: &reqwest::Client) -> (bool, Option<String>) {
    let Some(url) = url else {
        return (false, None);
    };
    let Ok(response) = client.get(url).send().await else {
        return (false, None);
    };
    if !response.status().is_success() {
        return (false, None);
    }
    let modified = response
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|value| value.to_str().ok())
        .and_then(http_date_to_utc);
    (true, modified)
}

/// GETs a probe URL and reports 2xx; transport failures and other statuses are misses and
/// the body is dropped unread (status-only probes are bounded by the client budgets).
async fn probe(url: Option<Url>, client: &reqwest::Client) -> bool {
    probe_last_modified(url, client).await.0
}

#[cfg(test)]
mod tests {
    use super::{http_date_to_utc, validate_latest_target};

    #[test]
    fn http_date_to_utc_parses_imf_fixdate_only() {
        assert_eq!(
            http_date_to_utc("Sat, 26 Dec 2026 14:00:53 GMT").as_deref(),
            Some("2026-12-26T14:00:53Z")
        );
        assert_eq!(http_date_to_utc("Sat, 26 Dec 2026 14:00:53 PST"), None);
        assert_eq!(http_date_to_utc("not-a-date"), None);
    }

    fn latest_target(url: &str) -> Option<String> {
        let origin = url::Url::parse("https://github.com").expect("static origin");
        validate_latest_target(
            &url::Url::parse(url).expect("parse target URL"),
            &origin,
            "NeuralNomadsAI",
            "CodeNomad",
            false,
        )
    }

    #[test]
    fn validate_latest_target_pins_the_owner_repo_tag_shape() {
        assert_eq!(
            latest_target("https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0")
                .as_deref(),
            Some("v1.3.0")
        );
        assert_eq!(
            latest_target("https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/"),
            None
        );
        assert_eq!(
            latest_target("https://evil.example/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0"),
            None
        );
    }

    #[test]
    fn validate_latest_target_refuses_percent_escaped_tags() {
        // Rune tags never need escaping and an escaped tag would not round-trip into the
        // asset URLs built from it, so any '%' in the tag segment is a miss.
        assert_eq!(
            latest_target("https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1%2E3%2E0"),
            None
        );
        assert_eq!(
            latest_target("https://github.com/NeuralNomadsAI/CodeNomad/releases/tag/v1.3.0%2Fevil"),
            None
        );
    }
}
