//! API-free release discovery: the stable feed's `releases/latest` redirect, the preview and
//! alpha feeds' `releases.atom` walk, and status-only release-asset probes. The signed
//! manifest stays the verification authority; this module only decides which release the
//! existing verified paths should fetch.

use std::time::Duration;

use semver::Version;
use url::Url;

use super::{
    GithubRelease, RUNE_MANIFEST_FILENAME, UpdateError, UpdateFeed,
    github::{DiscoveredRelease, discovered_release, fetch_installed_by_tag, finish_discovery},
    manifest::{ReleaseCandidate, android_apk_names, is_alpha_label, validate_update_url},
};

/// Connect budget for free-source requests, independent of the API client timeouts.
const FREE_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Total per-request budget for free-source requests.
const FREE_TOTAL_TIMEOUT: Duration = Duration::from_secs(10);
/// Maximum followed redirects; every hop is validated.
const FREE_MAX_REDIRECTS: usize = 5;
/// Maximum accepted `releases.atom` byte count.
const MAX_ATOM_BYTES: usize = 1024 * 1024;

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

/// Tries API-free discovery ahead of the GitHub API page walk. Stable follows the
/// `releases/latest` redirect; preview and alpha walk `releases.atom`. Every miss silently
/// falls back to the existing API path.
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
    android_only: bool,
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
                current_semver,
                allow_loopback_http,
                android_only,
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
                android_only,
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
    current_semver: &Version,
    allow_loopback_http: bool,
    android_only: bool,
) -> FreeDiscovery {
    let Some(latest_url) = free_url(free_origin, &[owner, repo, "releases", "latest"]) else {
        return FreeDiscovery::Miss;
    };
    let response = match free_client.get(latest_url).send().await {
        Ok(response) => response,
        Err(_) => return FreeDiscovery::Miss,
    };
    // The redirect's final URL is the signal only on a 2xx landing: an error page landing is
    // no tag at all (the monitor's stable check does the same).
    if !response.status().is_success() {
        return FreeDiscovery::Miss;
    }
    let Some(tag) = validate_latest_target(
        response.url(),
        free_origin,
        owner,
        repo,
        allow_loopback_http,
    ) else {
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
    if !probe(download(RUNE_MANIFEST_FILENAME), free_client).await {
        return FreeDiscovery::Miss;
    }
    if android_only {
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
/// probing assets until one complete channel match becomes the candidate record; selection
/// and the strictly-newer gate stay single-sourced through `github::finish_discovery`.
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
    android_only: bool,
) -> FreeDiscovery {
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
    // timestamp), serve the manifest probe, and — on Android — also serve an exact-name
    // APK and the manifest signature; incomplete entries are skipped so Android keeps
    // scanning for the newest APK-bearing release.
    let mut record = None;
    for entry in &entries {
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
        if android_only {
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

/// Fetches and parses `releases.atom` (1 MiB bound). Any transport, status, size, or parse
/// miss is None and the caller falls back to the API path.
async fn fetch_atom(client: &reqwest::Client, url: Url) -> Option<Vec<AtomEntry>> {
    let mut response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        let next_len = body.len().saturating_add(chunk.len());
        if next_len > MAX_ATOM_BYTES {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    parse_atom(&body)
}

/// One `releases.atom` feed entry: the release tag from the entry link and its optional
/// update timestamp. The updater's offers carry `PreviewOrdering` timestamps only, so the
/// release notes are not parsed.
struct AtomEntry {
    tag: String,
    updated: Option<String>,
}

/// Hand-rolled, fail-closed parser: None when the bytes are not a feed; Some(entries)
/// (possibly empty) otherwise, preserving document order (newest-first).
fn parse_atom(bytes: &[u8]) -> Option<Vec<AtomEntry>> {
    let text = std::str::from_utf8(bytes).ok()?;
    if !text.contains("<feed") {
        return None;
    }
    let mut entries = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("<entry>") {
        let block_end = rest[start..].find("</entry>")? + start;
        let block = &rest[start + "<entry>".len()..block_end];
        rest = &rest[block_end + "</entry>".len()..];
        // Entries without a usable tag link are skipped.
        let Some(tag) = link_tag(block) else { continue };
        entries.push(AtomEntry {
            tag,
            updated: element_text(block, "updated"),
        });
    }
    Some(entries)
}

/// Tag from the entry's first `<link … href="…">` containing `/releases/tag/`: the path
/// suffix after the last `/releases/tag/`, trimmed of a trailing `/`.
fn link_tag(block: &str) -> Option<String> {
    let mut rest = block;
    while let Some(start) = rest.find("<link") {
        let after = &rest[start + "<link".len()..];
        let Some(close) = after.find('>') else { break };
        let element = &after[..close];
        rest = &after[close + 1..];
        if let Some(href) = attr_value(element, "href")
            && let Some((_, tag)) = href.rsplit_once("/releases/tag/")
        {
            let tag = tag.trim_end_matches('/');
            if !tag.is_empty() {
                return Some(tag.to_owned());
            }
        }
    }
    None
}

/// Value of a double- or single-quoted `name="…"` attribute in an element's attribute text.
fn attr_value<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    for attr in element.split_ascii_whitespace() {
        let Some((key, value)) = attr.split_once('=') else {
            continue;
        };
        if key != name {
            continue;
        }
        let Some(quote) = value.chars().next() else {
            continue;
        };
        if quote != '"' && quote != '\'' {
            continue;
        }
        let end = value[1..].find(quote)?;
        return Some(&value[1..1 + end]);
    }
    None
}

/// Inner text of the first `<name…>…</name>` element in `block`.
fn element_text(block: &str, name: &str) -> Option<String> {
    let open = format!("<{name}");
    let start = block.find(&open)?;
    let after = &block[start + open.len()..];
    let inner = &after[after.find('>')? + 1..];
    let end = inner.find(&format!("</{name}>"))?;
    Some(inner[..end].to_string())
}

/// Synthesizes the `GithubRelease`-shaped record for an atom entry: the release carries the
/// manifest asset only where the caller probed it, and `prerelease` follows the tag shape
/// (a version without a pre-release component is a stable-shaped tag).
fn atom_release(entry: &AtomEntry) -> Option<GithubRelease> {
    let version = tag_version(&entry.tag)?;
    let prerelease = Version::parse(&version)
        .map(|semver| !semver.pre.is_empty())
        .unwrap_or(true);
    Some(GithubRelease {
        tag_name: entry.tag.clone(),
        draft: false,
        prerelease,
        published_at: entry.updated.clone(),
        asset_names: vec![RUNE_MANIFEST_FILENAME.to_string()],
    })
}

#[cfg(test)]
mod tests {
    use super::validate_latest_target;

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
