//! API-free release discovery for the stable feed: the `releases/latest` redirect plus
//! status-only release-asset probes. The signed manifest stays the verification authority;
//! this module only decides which release the existing verified paths should fetch.

use std::time::Duration;

use semver::Version;
use url::Url;

use super::{
    GithubRelease, RUNE_MANIFEST_FILENAME, UpdateError, UpdateFeed,
    github::{DiscoveredRelease, discovered_release},
    manifest::{ReleaseCandidate, android_apk_names, validate_update_url},
};

/// Connect budget for free-source requests, independent of the API client timeouts.
const FREE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Total per-request budget for free-source requests.
const FREE_TOTAL_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum followed redirects; every hop is validated.
const FREE_MAX_REDIRECTS: usize = 5;

/// Production free-source origin: the non-API host serving releases and their assets.
const GITHUB_RELEASES_ORIGIN: &str = "https://github.com";

/// Outcome of the API-free discovery attempt.
pub(crate) enum FreeDiscovery {
    /// A complete, gated free-path candidate.
    Candidate(DiscoveredRelease),
    /// The free path proved the installed build is current (no API fallback, no quota burn).
    UpToDate,
    /// Any free-path miss (404, invalid redirect, transport, parse, incomplete probes).
    Miss,
}

/// Tries API-free discovery ahead of the GitHub API page walk. Preview/alpha feeds always
/// miss until the `releases.atom` walk lands; every other miss silently falls back to the
/// existing API path.
pub(crate) async fn discover(
    client: &reqwest::Client,
    api_base: &Url,
    owner: &str,
    repo: &str,
    current_version: &str,
    current_semver: &Version,
    feed: UpdateFeed,
    allow_loopback_http: bool,
    android_only: bool,
) -> FreeDiscovery {
    // The shared API client is reserved for the by-tag installed-release probe added with
    // the atom walk; this module builds its own short-budget free client.
    let _ = client;
    if feed != UpdateFeed::Stable {
        return FreeDiscovery::Miss;
    }
    let Ok(free_client) = build_free_http_client(allow_loopback_http, current_version) else {
        return FreeDiscovery::Miss;
    };
    let free_origin = if api_base.scheme() == "http" {
        // Loopback fixtures serve the free endpoints on the API base origin itself.
        api_base.clone()
    } else {
        Url::parse(GITHUB_RELEASES_ORIGIN).expect("static https releases origin")
    };

    let Some(latest_url) = free_url(&free_origin, &[owner, repo, "releases", "latest"]) else {
        return FreeDiscovery::Miss;
    };
    let response = match free_client.get(latest_url).send().await {
        Ok(response) => response,
        Err(_) => return FreeDiscovery::Miss,
    };
    let Some(tag) =
        validate_latest_target(response.url(), &free_origin, owner, repo, allow_loopback_http)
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
            &free_origin,
            &[owner, repo, "releases", "download", &tag, filename],
        )
    };
    if !probe(download(RUNE_MANIFEST_FILENAME), &free_client).await {
        return FreeDiscovery::Miss;
    }
    if android_only {
        let [primary, legacy] = android_apk_names(&version);
        let apk_present = probe(download(&primary), &free_client).await
            || probe(download(&legacy), &free_client).await;
        let signature_present =
            probe(download(&format!("{RUNE_MANIFEST_FILENAME}.sig")), &free_client).await;
        if !apk_present || !signature_present {
            // Incomplete release: the API page walk reproduces today's
            // skip-to-the-older-complete-release behavior.
            return FreeDiscovery::Miss;
        }
    }

    let candidate = ReleaseCandidate {
        tag,
        version,
        preview_ordering: None,
    };
    let repository = format!("{owner}/{repo}");
    match discovered_release(candidate, api_base, owner, repo, &repository, allow_loopback_http) {
        Ok(found) => FreeDiscovery::Candidate(found),
        Err(_) => FreeDiscovery::Miss,
    }
}

/// Builds the free-source HTTP client: short budgets, a user agent, and redirects that are
/// validated per hop with the same fail-closed URL policy as the download client.
pub(crate) fn build_free_http_client(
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
    Some(segments[4].to_string())
}

/// Applies the shared `GithubRelease` tag→version rule (`rune-v`/`v` prefix strip).
fn tag_version(tag: &str) -> Option<String> {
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

/// GETs a probe URL and reports 2xx; transport failures and other statuses are misses and
/// the body is dropped unread (status-only probes are bounded by the client budgets).
async fn probe(url: Option<Url>, client: &reqwest::Client) -> bool {
    let Some(url) = url else {
        return false;
    };
    match client.get(url).send().await {
        Ok(response) => response.status().is_success(),
        Err(_) => false,
    }
}
