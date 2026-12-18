//! Free release discovery for the self-updater (github.com without the api.github.com quota):
//! the `releases/latest` redirect plus a status-only manifest probe decide the stable check
//! with zero API requests. Every miss (invalid redirect, transport error, non-stable tag,
//! probe 404, unusable versions) falls back silently to the existing API page walk.

use std::time::Duration;

use reqwest::Client;
use semver::Version;
use url::Url;

use super::{Feed, MANIFEST_NAME, ReleaseRecord, is_loopback_host, redirect_policy, release_asset_url, validate_url};

/// Free-path request budgets, independent of run()'s 120 s overall timeout (which keeps
/// bounding the actual manifest download and verify): connect ≈5 s, total ≈10 s per request.
const CONNECT_BUDGET: Duration = Duration::from_secs(5);
const TOTAL_BUDGET: Duration = Duration::from_secs(10);

pub(super) enum FreeDiscovery {
    /// Free path missed (404, invalid redirect, transport, non-stable tag, incomplete
    /// probe): use the existing API page walk.
    Miss,
    /// Free path decided the outcome: a gated candidate, or none (up to date).
    Decided(Option<ReleaseRecord>),
}

/// Free-source discovery for `feed`. Stage 1 implements the Stable arm; Preview|Alpha
/// return Miss until the releases.atom arm lands. `client` is run()'s API client, used only
/// for the by-tag installed-release fallback probe of that arm.
pub(super) async fn discover(
    _client: &Client,
    api_base: &str,
    owner: &str,
    repo: &str,
    current_version: &str,
    feed: Feed,
    allow_loopback_http: bool,
) -> Result<FreeDiscovery, String> {
    if !matches!(feed, Feed::Stable) {
        return Ok(FreeDiscovery::Miss);
    }
    let Some(origin) = free_origin(api_base, allow_loopback_http) else {
        return Ok(FreeDiscovery::Miss);
    };
    let Ok(free) = free_client(current_version, allow_loopback_http) else {
        return Ok(FreeDiscovery::Miss);
    };
    let Some(latest) = origin_url(&origin, owner, repo, &["releases", "latest"]) else {
        return Ok(FreeDiscovery::Miss);
    };
    let Some(tag) = redirect_tag(&free, latest, &origin, owner, repo, allow_loopback_http).await else {
        return Ok(FreeDiscovery::Miss);
    };
    // Stable tags only: plain (or rune-prefixed) vX.Y.Z. Anything else is the API walk's job.
    let Some(candidate_version) =
        stable_tag_version(&tag).and_then(|v| Version::parse(v).ok().filter(|v| v.pre.is_empty()))
    else {
        return Ok(FreeDiscovery::Miss);
    };
    let Ok(manifest_url) = release_asset_url(origin.as_str(), owner, repo, &tag, MANIFEST_NAME) else {
        return Ok(FreeDiscovery::Miss);
    };
    if !probe(&free, &manifest_url, allow_loopback_http).await {
        return Ok(FreeDiscovery::Miss);
    }
    let current =
        Version::parse(current_version).map_err(|_| format!("invalid installed version '{current_version}'"))?;
    if candidate_version.cmp_precedence(&current).is_gt() {
        Ok(FreeDiscovery::Decided(Some(ReleaseRecord {
            tag_name: tag,
            draft: false,
            prerelease: false,
            // The stable gate never consults timestamps and the record flows straight into
            // the unchanged manifest download/verify tail, so no publication time is needed.
            published_at: None,
            assets: vec![MANIFEST_NAME.into()],
        })))
    } else {
        Ok(FreeDiscovery::Decided(None))
    }
}

/// Free origin derived from the API base (spec rule): `https://github.com` when the API
/// base is https, the API base itself when it is an allowed loopback http base (fixtures).
fn free_origin(api_base: &str, allow_loopback_http: bool) -> Option<Url> {
    let parsed = Url::parse(api_base.trim()).ok()?;
    match parsed.scheme() {
        "https" => Some(Url::parse("https://github.com").ok()?),
        "http" if allow_loopback_http && parsed.host().is_some_and(|host| is_loopback_host(&host)) => Some(parsed),
        _ => None,
    }
}

/// Request URL `{origin}/{owner}/{repo}/{tail…}`, None when the origin cannot host segments.
fn origin_url(origin: &Url, owner: &str, repo: &str, tail: &[&str]) -> Option<Url> {
    let mut url = origin.clone();
    {
        let mut segs = url.path_segments_mut().ok()?;
        segs.clear();
        segs.push(owner);
        segs.push(repo);
        segs.extend(tail.iter().copied());
    }
    Some(url)
}

/// Free-path client: the shared validated redirect policy, a short per-request budget, and
/// no proxy when loopback http fixtures are allowed (mirrors run()'s client).
fn free_client(current_version: &str, allow_loopback_http: bool) -> Result<Client, String> {
    let mut builder = Client::builder()
        .user_agent(format!("codenomad-rs/{current_version}"))
        .connect_timeout(CONNECT_BUDGET)
        .timeout(TOTAL_BUDGET)
        .redirect(redirect_policy(allow_loopback_http));
    if allow_loopback_http {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|e| format!("failed to build HTTP client: {e}"))
}

/// Tag from GET {origin}/{owner}/{repo}/releases/latest (redirects followed; the final URL
/// strictly validated). None on any miss; the body is never read — the final URL is the
/// signal. Percent-escaped tags are refused: rune tags never need escaping and an escaped
/// tag would not round-trip into the asset URLs built from it.
async fn redirect_tag(
    client: &Client,
    url: Url,
    origin: &Url,
    owner: &str,
    repo: &str,
    allow_loopback_http: bool,
) -> Option<String> {
    let response = client.get(url).send().await.ok()?;
    let final_url = response.url();
    let tag = final_url.path().strip_prefix(&format!("/{owner}/{repo}/releases/tag/"))?;
    let scheme_ok = final_url.scheme() == "https" || (allow_loopback_http && final_url.scheme() == "http");
    (scheme_ok && final_url.host_str() == origin.host_str() && !tag.is_empty() && !tag.contains(['/', '%']))
        .then(|| tag.to_owned())
}

/// Status-only GET: 2xx = true; the body is dropped unread.
async fn probe(client: &Client, url: &Url, allow_loopback_http: bool) -> bool {
    if validate_url(url.as_str(), allow_loopback_http).is_err() {
        return false;
    }
    matches!(client.get(url.clone()).send().await, Ok(response) if response.status().is_success())
}

/// Version embedded in a release tag — the same `rune-v`/`v` stripping as
/// `ReleaseRecord::version()` (kept in sync with it).
fn stable_tag_version(tag: &str) -> Option<&str> {
    let stripped = tag
        .strip_prefix("rune-v")
        .or_else(|| tag.strip_prefix("rune-V"))
        .or_else(|| tag.strip_prefix(['v', 'V']))
        .unwrap_or(tag);
    stripped.starts_with(|c: char| c.is_ascii_digit()).then_some(stripped)
}
