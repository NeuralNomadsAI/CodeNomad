//! GitHub Releases API discovery for `stable`, `preview`, and `alpha` Rune feeds.

use reqwest::StatusCode;
use semver::Version;
use serde_json::Value;
use url::Url;

use super::{
    GithubRelease, RUNE_MANIFEST_FILENAME, ReleaseCandidate, UpdateError, UpdateFeed, free,
    manifest::{
        RUNE_STABLE_TAG_PREFIX, android_apk_names, ios_ipa_name, latest_rune_release,
        parse_repository, select_release_candidate, validate_update_url,
    },
    stage::build_http_client,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReleaseAssetFilter {
    Any,
    AndroidApk,
    IosIpa,
}

/// Default GitHub REST API origin used for production release discovery.
pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";

/// Default GitHub repository hosting CodeNomad Rune releases.
pub const DEFAULT_GITHUB_REPOSITORY: &str = "NeuralNomadsAI/CodeNomad";

const MAX_RELEASES_JSON_BYTES: usize = 8 * 1024 * 1024;
const MAX_SINGLE_RELEASE_JSON_BYTES: usize = 1024 * 1024;
const MAX_RELEASE_PAGES: usize = 20;

/// A candidate GitHub release carrying `latest-rune.json`, paired with its repository-bound
/// manifest and release page URLs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredRelease {
    pub candidate: ReleaseCandidate,
    pub manifest_url: String,
    pub release_url: String,
}

/// Discovers the newest installable Rune release from GitHub Releases for `feed`
/// (fail-closed HTTPS only).
pub async fn fetch_release_candidate(
    api_base_url: &str,
    repository: &str,
    current_version: &str,
    feed: UpdateFeed,
) -> Result<Option<DiscoveredRelease>, UpdateError> {
    fetch_release_candidate_with_policy(
        api_base_url,
        repository,
        current_version,
        feed,
        false,
        ReleaseAssetFilter::Any,
    )
    .await
}

/// Discovers only Rune releases that publish an Android upgrade APK.
pub async fn fetch_android_release_candidate(
    api_base_url: &str,
    repository: &str,
    current_version: &str,
    feed: UpdateFeed,
) -> Result<Option<DiscoveredRelease>, UpdateError> {
    fetch_release_candidate_with_policy(
        api_base_url,
        repository,
        current_version,
        feed,
        false,
        ReleaseAssetFilter::AndroidApk,
    )
    .await
}

/// Discovers only Rune releases that publish an unsigned iOS IPA for manual sideloading.
pub async fn fetch_ios_release_candidate(
    api_base_url: &str,
    repository: &str,
    current_version: &str,
    feed: UpdateFeed,
) -> Result<Option<DiscoveredRelease>, UpdateError> {
    fetch_release_candidate_with_policy(
        api_base_url,
        repository,
        current_version,
        feed,
        false,
        ReleaseAssetFilter::IosIpa,
    )
    .await
}

pub(crate) async fn fetch_release_candidate_with_policy(
    api_base_url: &str,
    repository: &str,
    current_version: &str,
    feed: UpdateFeed,
    allow_loopback_http: bool,
    filter: ReleaseAssetFilter,
) -> Result<Option<DiscoveredRelease>, UpdateError> {
    let (owner, repo) = parse_repository(repository)?;
    let api_base = validate_update_url(api_base_url, allow_loopback_http)?;
    let current_semver =
        Version::parse(current_version.trim()).map_err(|_| UpdateError::InvalidVersion {
            version: current_version.to_string(),
        })?;
    let client = build_http_client(allow_loopback_http, current_version)?;

    match free::discover(
        &client,
        &api_base,
        owner,
        repo,
        current_version,
        &current_semver,
        feed,
        allow_loopback_http,
        filter,
        free::WALK_PROBE_BUDGET,
    )
    .await
    {
        free::FreeDiscovery::Candidate(found) => return Ok(Some(found)),
        free::FreeDiscovery::UpToDate => return Ok(None),
        free::FreeDiscovery::Miss => {}
    }

    let (releases, installed) = match feed {
        UpdateFeed::Stable => {
            let mut candidates = Vec::new();
            let mut page = 1;
            loop {
                let query = format!("per_page=100&page={page}");
                let mut releases = fetch_releases(&client, &api_base, owner, repo, &query).await?;
                let last_page = releases.len() < 100 || page >= MAX_RELEASE_PAGES;
                match filter {
                    ReleaseAssetFilter::Any => {}
                    ReleaseAssetFilter::AndroidApk => releases.retain(has_android_apk),
                    ReleaseAssetFilter::IosIpa => releases.retain(has_ios_ipa),
                }
                if let Some(stable) = latest_rune_release(&releases, feed) {
                    candidates.push(stable.clone());
                }
                if last_page {
                    break;
                }
                page += 1;
            }
            (candidates, None)
        }
        UpdateFeed::Preview | UpdateFeed::Alpha => {
            let mut list = Vec::new();
            let mut listed_installed = None;
            let mut page = 1;
            loop {
                let query = format!("per_page=100&page={page}");
                let mut releases = fetch_releases(&client, &api_base, owner, repo, &query).await?;
                let last_page = releases.len() < 100 || page >= MAX_RELEASE_PAGES;
                if listed_installed.is_none() {
                    listed_installed = releases
                        .iter()
                        .find(|release| {
                            release.is_installed(current_version)
                                && release
                                    .asset_names
                                    .iter()
                                    .any(|name| name == RUNE_MANIFEST_FILENAME)
                        })
                        .cloned();
                }
                match filter {
                    ReleaseAssetFilter::Any => {}
                    ReleaseAssetFilter::AndroidApk => releases.retain(has_android_apk),
                    ReleaseAssetFilter::IosIpa => releases.retain(has_ios_ipa),
                }
                if let Some(release) = latest_rune_release(&releases, feed) {
                    list.push(release.clone());
                }
                if last_page || (filter == ReleaseAssetFilter::Any && !list.is_empty()) {
                    break;
                }
                page += 1;
            }
            let installed = if listed_installed.is_some() {
                listed_installed
            } else if select_release_candidate(&list, None, current_version, feed).is_some() {
                fetch_installed_by_tag(
                    &client,
                    &api_base,
                    owner,
                    repo,
                    current_version,
                    &current_semver,
                )
                .await?
            } else {
                None
            };
            (list, installed)
        }
    };

    finish_discovery(
        &releases,
        installed.as_ref(),
        current_version,
        &current_semver,
        feed,
        &api_base,
        owner,
        repo,
        repository,
        allow_loopback_http,
    )
}

/// Builds the discovered release offer, keeping loopback fixtures on the API base origin
/// while production uses the official `github.com` release asset URLs.
pub(crate) fn discovered_release(
    candidate: ReleaseCandidate,
    api_base: &Url,
    owner: &str,
    repo: &str,
    repository: &str,
    allow_loopback_http: bool,
) -> Result<DiscoveredRelease, UpdateError> {
    let manifest_url = if allow_loopback_http && api_base.scheme() == "http" {
        api_url(
            api_base,
            owner,
            repo,
            &[
                "releases",
                "download",
                &candidate.tag,
                RUNE_MANIFEST_FILENAME,
            ],
            None,
        )?
        .into()
    } else {
        candidate.manifest_url(repository)?.into()
    };
    let release_url = candidate.release_page_url(repository)?.into();

    Ok(DiscoveredRelease {
        candidate,
        manifest_url,
        release_url,
    })
}

/// Resolves the installed release through the by-tag API probes (`rune-v`/`v` prefixes by
/// installed build shape), used when the feed listing carries no installed entry.
pub(crate) async fn fetch_installed_by_tag(
    client: &reqwest::Client,
    api_base: &Url,
    owner: &str,
    repo: &str,
    current_version: &str,
    current_semver: &Version,
) -> Result<Option<GithubRelease>, UpdateError> {
    let prefixes: &[_] = if current_semver.pre.is_empty() {
        &[RUNE_STABLE_TAG_PREFIX, "v"]
    } else {
        &["v"]
    };
    let mut installed = None;
    for prefix in prefixes {
        let tag = format!("{prefix}{}", current_version.trim());
        let tag_url = api_url(api_base, owner, repo, &["releases", "tags", &tag], None)?;
        if let Some(value) = fetch_json(client, tag_url, MAX_SINGLE_RELEASE_JSON_BYTES).await? {
            let release = parse_release(&value)?;
            if release.tag_name != tag || !release.is_installed(current_version) {
                return Err(UpdateError::InvalidManifest {
                    reason: "GitHub release does not match the installed tag".into(),
                });
            }
            installed = Some(release);
            break;
        }
    }
    Ok(installed)
}

/// Shared discovery tail: selects the newest feed release against the installed baseline,
/// applies the strictly-newer SemVer gate when publication ordering is unavailable, and
/// builds the offer. Consumers pass their candidate list shaped like API release listings.
#[allow(clippy::too_many_arguments)]
pub(crate) fn finish_discovery(
    list: &[GithubRelease],
    installed: Option<&GithubRelease>,
    current_version: &str,
    current_semver: &Version,
    feed: UpdateFeed,
    api_base: &Url,
    owner: &str,
    repo: &str,
    repository: &str,
    allow_loopback_http: bool,
) -> Result<Option<DiscoveredRelease>, UpdateError> {
    let Some(candidate) = select_release_candidate(list, installed, current_version, feed) else {
        return Ok(None);
    };

    // When ordering falls back to SemVer (stable feed or installed build unknown to GitHub),
    // only offer releases strictly newer than the installed build.
    if candidate.preview_ordering.is_none() {
        let next_semver =
            Version::parse(&candidate.version).map_err(|_| UpdateError::InvalidVersion {
                version: candidate.version.clone(),
            })?;
        if !next_semver.cmp_precedence(current_semver).is_gt() {
            return Ok(None);
        }
    }

    discovered_release(
        candidate,
        api_base,
        owner,
        repo,
        repository,
        allow_loopback_http,
    )
    .map(Some)
}

fn has_android_apk(release: &GithubRelease) -> bool {
    release.version().is_some_and(|version| {
        let names = android_apk_names(version);
        names.iter().any(|name| release.asset_names.contains(name))
            && release
                .asset_names
                .iter()
                .any(|name| name == "latest-rune.json.sig")
    })
}

fn has_ios_ipa(release: &GithubRelease) -> bool {
    release
        .version()
        .is_some_and(|version| release.asset_names.contains(&ios_ipa_name(version)))
}

async fn fetch_releases(
    client: &reqwest::Client,
    api_base: &Url,
    owner: &str,
    repo: &str,
    query: &str,
) -> Result<Vec<GithubRelease>, UpdateError> {
    let url = api_url(api_base, owner, repo, &["releases"], Some(query))?;
    match fetch_json(client, url, MAX_RELEASES_JSON_BYTES).await? {
        Some(Value::Array(items)) => items.iter().map(parse_release).collect(),
        Some(_) => Err(UpdateError::InvalidManifest {
            reason: "GitHub releases response must be a JSON array".into(),
        }),
        None => Err(UpdateError::Http {
            reason: "GitHub releases list returned HTTP 404".into(),
        }),
    }
}

fn api_url(
    base: &Url,
    owner: &str,
    repo: &str,
    segments: &[&str],
    query: Option<&str>,
) -> Result<Url, UpdateError> {
    let mut url = base.clone();
    url.set_query(None);
    url.set_fragment(None);
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|_| UpdateError::InvalidUrl {
                url: base.as_str().to_string(),
                reason: "API base URL cannot accept path segments".into(),
            })?;
        path.clear();
        path.push("repos");
        path.push(owner);
        path.push(repo);
        for segment in segments {
            path.push(segment);
        }
    }
    url.set_query(query);
    Ok(url)
}

async fn fetch_json(
    client: &reqwest::Client,
    url: Url,
    max_bytes: usize,
) -> Result<Option<Value>, UpdateError> {
    let mut response = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .send()
        .await
        .map_err(|err| UpdateError::Http {
            reason: err.to_string(),
        })?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    if !response.status().is_success() {
        return Err(UpdateError::Http {
            reason: format!("GitHub API request returned HTTP {}", response.status()),
        });
    }
    let limit = max_bytes as u64;
    if let Some(len) = response.content_length()
        && len > limit
    {
        return Err(UpdateError::PayloadTooLarge { limit, actual: len });
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|err| UpdateError::Http {
        reason: err.to_string(),
    })? {
        let next_len = bytes.len().saturating_add(chunk.len());
        if next_len > max_bytes {
            return Err(UpdateError::PayloadTooLarge {
                limit,
                actual: next_len as u64,
            });
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|err| UpdateError::InvalidManifest {
            reason: format!("GitHub API JSON parse error: {err}"),
        })
}

fn parse_release(value: &Value) -> Result<GithubRelease, UpdateError> {
    parse_github_release(value).ok_or_else(|| UpdateError::InvalidManifest {
        reason: "GitHub response contains an invalid release".into(),
    })
}

fn parse_github_release(value: &Value) -> Option<GithubRelease> {
    let obj = value.as_object()?;
    let tag_name = obj.get("tag_name").and_then(Value::as_str)?.trim();
    if tag_name.is_empty() {
        return None;
    }
    let draft = obj.get("draft")?.as_bool()?;
    let prerelease = obj.get("prerelease")?.as_bool()?;
    let published_at = obj
        .get("published_at")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let asset_names = obj
        .get("assets")?
        .as_array()?
        .iter()
        .map(|asset| asset.get("name")?.as_str().map(str::to_string))
        .collect::<Option<_>>()?;
    let release = GithubRelease {
        tag_name: tag_name.to_string(),
        draft,
        prerelease,
        published_at,
        asset_names,
    };
    (draft || release.published().is_some()).then_some(release)
}
