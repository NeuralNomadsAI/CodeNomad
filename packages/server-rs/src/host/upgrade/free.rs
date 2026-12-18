//! Free release discovery for the self-updater (github.com without the api.github.com quota):
//! the stable check follows the `releases/latest` redirect plus a status-only manifest probe,
//! and Preview|Alpha walk `releases.atom` with the same probes — zero API requests on the
//! happy path. Every miss (invalid redirect, transport error, non-matching tag, probe 404,
//! feed miss, unusable versions) falls back silently to the existing API page walk.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use reqwest::Client;
use semver::Version;
use url::Url;

use super::{
    Context, Feed, MANIFEST_NAME, MANIFEST_SIG_NAME, ReleaseRecord, fetch_installed_release, fetch_releases,
    is_alpha_label, is_loopback_host, redirect_policy, release_asset_url, tag_version, validate_url,
};

/// Free-path request budgets, independent of run()'s 120 s overall timeout (which keeps
/// bounding the actual manifest download and verify): connect ≈5 s, total ≈10 s per request.
const CONNECT_BUDGET: Duration = Duration::from_secs(5);
const TOTAL_BUDGET: Duration = Duration::from_secs(10);
/// Aggregate probe budget of the releases.atom walk: once the walk's cumulative elapsed
/// time exceeds it, no further entries are probed (the walk uses the match it gathered or
/// misses to the API page walk). Bounds a feed of unresponsive probe routes to ~25 s.
pub(super) const WALK_PROBE_BUDGET: Duration = Duration::from_secs(25);

/// Cumulative deadline for an atom walk's probe spend: consult before an entry's probes.
/// Once expired it stays expired for the rest of the walk.
pub(super) struct ProbeDeadline {
    start: std::time::Instant,
    budget: Duration,
}

impl ProbeDeadline {
    pub(super) fn new(budget: Duration) -> Self {
        Self { start: std::time::Instant::now(), budget }
    }

    pub(super) fn expired(&self) -> bool {
        self.start.elapsed() >= self.budget
    }
}

pub(super) enum FreeDiscovery {
    /// Free path missed (404, invalid redirect, transport, non-stable tag, incomplete
    /// probe): use the existing API page walk.
    Miss,
    /// Free path decided the outcome: a gated candidate, or none (up to date).
    Decided(Option<ReleaseRecord>),
}

/// Free-source discovery for `feed`: the Stable arm decides via the `releases/latest`
/// redirect, Preview|Alpha via the `releases.atom` walk. `client` is run()'s API client,
/// used only for the by-tag installed-release fallback probe of the atom arm.
/// `probe_budget` bounds the atom walk's aggregate probe spend.
pub(super) async fn discover(
    client: &Client,
    api_base: &str,
    owner: &str,
    repo: &str,
    current_version: &str,
    feed: Feed,
    allow_loopback_http: bool,
    probe_budget: Duration,
) -> Result<FreeDiscovery, String> {
    let Some(origin) = free_origin(api_base, allow_loopback_http) else {
        return Ok(FreeDiscovery::Miss);
    };
    let Ok(free) = free_client(current_version, allow_loopback_http) else {
        return Ok(FreeDiscovery::Miss);
    };
    if !matches!(feed, Feed::Stable) {
        return atom_discover(
            client,
            &free,
            &origin,
            api_base,
            owner,
            repo,
            current_version,
            feed,
            allow_loopback_http,
            probe_budget,
        )
        .await;
    }
    let Some(latest) = origin_url(&origin, owner, repo, &["releases", "latest"]) else {
        return Ok(FreeDiscovery::Miss);
    };
    let Some(tag) = redirect_tag(&free, latest, &origin, owner, repo, allow_loopback_http).await else {
        return Ok(FreeDiscovery::Miss);
    };
    // Stable tags only: plain (or rune-prefixed) vX.Y.Z. Anything else is the API walk's job.
    let Some(candidate_version) = tag_version(&tag).and_then(|v| Version::parse(v).ok().filter(|v| v.pre.is_empty()))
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
/// strictly validated, and its landing must answer 2xx — an error page landing is no tag,
/// mirroring the monitor's stable check). None on any miss; the body is never read — the
/// final URL is the signal. Percent-escaped tags are refused: rune tags never need escaping
/// and an escaped tag would not round-trip into the asset URLs built from it.
async fn redirect_tag(
    client: &Client,
    url: Url,
    origin: &Url,
    owner: &str,
    repo: &str,
    allow_loopback_http: bool,
) -> Option<String> {
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let final_url = response.url();
    let tag = final_url.path().strip_prefix(&format!("/{owner}/{repo}/releases/tag/"))?;
    let scheme_ok = final_url.scheme() == "https" || (allow_loopback_http && final_url.scheme() == "http");
    // Pin the final URL to the origin by host and effective port (loopback fixtures run on
    // exact ports; a same-host cross-port redirect would land on a different server).
    let same_endpoint =
        final_url.host() == origin.host() && final_url.port_or_known_default() == origin.port_or_known_default();
    (scheme_ok && same_endpoint && !tag.is_empty() && !tag.contains(['/', '%'])).then(|| tag.to_owned())
}

/// Status-only GET: 2xx = true; the body is dropped unread.
async fn probe(client: &Client, url: &Url, allow_loopback_http: bool) -> bool {
    if validate_url(url.as_str(), allow_loopback_http).is_err() {
        return false;
    }
    matches!(client.get(url.clone()).send().await, Ok(response) if response.status().is_success())
}

/// Status-only manifest probe, memoized per tag in `probed`: the channel walk and the
/// installed-window scan can both ask about the same tag (the self-up-to-date walk probes
/// the installed tag's manifest in both), and one status GET per tag is enough — a repeated
/// answer cannot differ.
async fn probe_manifest_cached(
    client: &Client,
    origin: &Url,
    owner: &str,
    repo: &str,
    tag: &str,
    probed: &mut HashMap<String, bool>,
    allow_loopback_http: bool,
) -> bool {
    if let Some(&hit) = probed.get(tag) {
        return hit;
    }
    let present = match release_asset_url(origin.as_str(), owner, repo, tag, MANIFEST_NAME) {
        Ok(manifest_url) => probe(client, &manifest_url, allow_loopback_http).await,
        Err(_) => false,
    };
    probed.insert(tag.to_owned(), present);
    present
}

// --- Preview|Alpha arm: the releases.atom walk ---

/// 1 MiB bound for the atom feed body.
const ATOM_LIMIT: usize = 1 << 20;

/// One `releases.atom` entry: the release tag from its tag link and its `<updated>` stamp.
/// host/upgrade never surfaces release notes, so entries carry no content.
pub(super) struct AtomEntry {
    pub(super) tag: String,
    pub(super) updated: Option<String>,
}

/// Preview|Alpha arm: walk `releases.atom` newest-first, probing each channel match's
/// manifest asset (status-only; a probe miss skips the entry, mirroring the API walk's page
/// behavior), and stop at the first complete match. The whole walk's probe spend is bounded
/// by `probe_budget`: past it no further entries are probed, and the walk either uses the
/// match it already gathered or misses to the API page walk. The installed baseline comes
/// from the feed window when the running version's tag is in it, else the existing by-tag
/// API probe; selection stays single-sourced in `select_candidate_with_installed`. Any miss
/// (fetch, parse, no channel match) → Miss → the API page walk.
async fn atom_discover(
    client: &Client,
    free: &Client,
    origin: &Url,
    api_base: &str,
    owner: &str,
    repo: &str,
    current_version: &str,
    feed: Feed,
    allow_loopback_http: bool,
    probe_budget: Duration,
) -> Result<FreeDiscovery, String> {
    let deadline = ProbeDeadline::new(probe_budget);
    let Some(entries) = atom_feed(free, origin, owner, repo).await else {
        return Ok(FreeDiscovery::Miss);
    };
    // Manifest-probe memo: the channel walk and the installed-window scan can both ask
    // about the same tag (the self-up-to-date walk probes the installed tag's manifest in
    // both), and one status GET per tag is enough — a repeated answer cannot differ.
    let mut probed: HashMap<String, bool> = HashMap::new();
    let mut matched = None;
    for entry in &entries {
        if deadline.expired() {
            break;
        }
        // Channel predicate: Alpha takes any tag; Preview skips alpha-labeled tags before
        // any probe is spent on them.
        if matches!(feed, Feed::Preview) && is_alpha_label(&entry.tag) {
            continue;
        }
        if probe_manifest_cached(free, origin, owner, repo, &entry.tag, &mut probed, allow_loopback_http).await {
            matched = Some(entry);
            break;
        }
    }
    let Some(entry) = matched else {
        return Ok(FreeDiscovery::Miss);
    };
    // Fail-closed on junk candidate versions: the matched candidate is skipped here (the
    // free path answers Miss, never a propagated selection error), and the API walk then
    // makes its own decision — its selection propagates the same junk version as an error.
    if tag_version(&entry.tag).is_none_or(|v| Version::parse(v).is_err()) {
        return Ok(FreeDiscovery::Miss);
    }
    let mut assets = vec![MANIFEST_NAME.to_owned()];
    // "Verify when present": record the detached signature only when its probe answers 200,
    // so run()'s verify tail treats the record exactly like an API-sourced one.
    if let Ok(sig_url) = release_asset_url(origin.as_str(), owner, repo, &entry.tag, MANIFEST_SIG_NAME) {
        if probe(free, &sig_url, allow_loopback_http).await {
            assets.push(MANIFEST_SIG_NAME.to_owned());
        }
    }
    let candidate = ReleaseRecord {
        tag_name: entry.tag.clone(),
        draft: false,
        prerelease: tag_prerelease(&entry.tag),
        published_at: entry.updated.clone(),
        assets,
    };
    // Installed baseline: the window's entry for the running version — only when the feed
    // timestamps it and its manifest probe answers (monitor/updater parity): an entry whose
    // <updated> is missing or unparseable cannot be the baseline, so the by-tag API probe
    // below decides, and a record whose manifest probe missed claims no asset, leaving
    // selection's SemVer gate in charge instead of a phantom timestamp baseline. The by-tag
    // probe runs only now that a candidate exists, so a feed with no channel match never
    // spends an API request.
    let mut installed_in_window = None;
    for entry in &entries {
        if deadline.expired() {
            break;
        }
        if tag_version(&entry.tag) != Some(current_version) {
            continue;
        }
        let timestamped = entry
            .updated
            .as_deref()
            .and_then(|updated| updated.parse::<jiff::Timestamp>().ok())
            .is_some();
        if !timestamped {
            continue;
        }
        let has_manifest =
            probe_manifest_cached(free, origin, owner, repo, &entry.tag, &mut probed, allow_loopback_http).await;
        installed_in_window = Some(ReleaseRecord {
            tag_name: entry.tag.clone(),
            draft: false,
            prerelease: tag_prerelease(&entry.tag),
            published_at: entry.updated.clone(),
            assets: if has_manifest { vec![MANIFEST_NAME.to_owned()] } else { Vec::new() },
        });
        break;
    }
    let installed = if installed_in_window.is_some() {
        None
    } else {
        fetch_installed_release(client, api_base, owner, repo, current_version, allow_loopback_http).await?
    };
    let mut window = vec![candidate];
    if let Some(record) = installed_in_window {
        window.push(record);
    }
    match select_candidate_with_installed(&window, installed.as_ref(), current_version, feed)? {
        Some(record) => Ok(FreeDiscovery::Decided(Some(record.clone()))),
        None => Ok(FreeDiscovery::Decided(None)),
    }
}

/// Prerelease flag from tag shape (spec Stage 2): a version with a pre-release segment
/// (dev/alpha/…) is a prerelease; an unversioned tag or an unparseable version counts as
/// one (fail-closed, matching the updater's atom arm).
pub(super) fn tag_prerelease(tag: &str) -> bool {
    tag_version(tag).is_none_or(|v| Version::parse(v).map(|parsed| !parsed.pre.is_empty()).unwrap_or(true))
}

/// Entries of GET {origin}/{owner}/{repo}/releases.atom (1 MiB bound) — None on any
/// transport, non-2xx, oversize, or parse miss (fail-closed: the caller falls back).
async fn atom_feed(client: &Client, origin: &Url, owner: &str, repo: &str) -> Option<Vec<AtomEntry>> {
    let url = origin_url(origin, owner, repo, &["releases.atom"])?;
    let mut response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if body.len() + chunk.len() > ATOM_LIMIT {
            return None;
        }
        body.extend_from_slice(&chunk);
    }
    parse_atom(&body)
}

/// Hand-rolled, fail-closed parser: None when the bytes are not a feed; Some(entries)
/// (possibly empty) otherwise, preserving document order (newest-first). Entries without a
/// usable tag link are skipped. Same rules as the monitor's parser, minus content parsing
/// (host/upgrade never surfaces notes) and unescaping (tags and timestamps carry no XML
/// entities; an exotic value fails closed downstream — unknown tag link, unparsable stamp).
pub(super) fn parse_atom(bytes: &[u8]) -> Option<Vec<AtomEntry>> {
    let text = std::str::from_utf8(bytes).ok()?;
    if !text.contains("<feed") {
        return None;
    }
    let mut entries = Vec::new();
    let mut rest = text;
    while let Some(start) = find_entry_open(rest) {
        let open_end = rest[start..].find('>')? + start + 1;
        let block_end = rest[open_end..].find("</entry>")? + open_end;
        let block = &rest[open_end..block_end];
        rest = &rest[block_end + "</entry>".len()..];
        let Some(tag) = link_tag(block) else { continue };
        entries.push(AtomEntry { tag, updated: element_text(block, "updated").map(str::to_owned) });
    }
    Some(entries)
}

/// Offset of the next `<entry>` opening element, tolerating attributes and whitespace in
/// the tag (`<entry>`, `<entry >`, `<entry xml:base="…">`); `<entry` followed by any other
/// character opens a differently named element and is never an entry. None when no entry
/// opens.
fn find_entry_open(text: &str) -> Option<usize> {
    let mut scanned = 0;
    let mut rest = text;
    while let Some(start) = rest.find("<entry") {
        let after = &rest[start + "<entry".len()..];
        match after.chars().next() {
            Some(next) if next == '>' || next.is_ascii_whitespace() => return Some(scanned + start),
            _ => {}
        }
        scanned += start + "<entry".len();
        rest = after;
    }
    None
}

/// Tag from the entry's first `<link … href="…">` containing `/releases/tag/`: the path suffix
/// after the last `/releases/tag/`, trimmed of a trailing `/`.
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
        let Some((key, value)) = attr.split_once('=') else { continue };
        if key != name {
            continue;
        }
        let Some(quote) = value.chars().next() else { continue };
        if quote != '"' && quote != '\'' {
            continue;
        }
        let end = value[1..].find(quote)?;
        return Some(&value[1..1 + end]);
    }
    None
}

/// Raw inner text of the first `<name…>…</name>` element in `block`.
fn element_text<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}");
    let start = block.find(&open)?;
    let after = &block[start + open.len()..];
    let inner = &after[after.find('>')? + 1..];
    let end = inner.find(&format!("</{name}>"))?;
    Some(&inner[..end])
}

// --- The API-walk fallback and the shared selection it gates through ---

/// The free-path miss fallback: the existing API page walk — newest eligible release, the
/// Preview|Alpha installed baseline (the by-tag probe when the pages lack the running
/// version), gated through the shared `select_candidate_with_installed`. `Ok(None)` = up to date.
pub(super) async fn api_walk_candidate(
    client: &Client,
    ctx: &Context,
    owner: &str,
    repo_name: &str,
) -> Result<Option<ReleaseRecord>, String> {
    let releases = fetch_releases(client, &ctx.api_base, owner, repo_name, ctx.feed, ctx.allow_loopback_http).await?;
    let Some(newest) = newest_eligible_release(&releases, ctx.feed) else {
        return Ok(None);
    };
    if newest.version() == Some(ctx.current_version.as_str()) {
        return Ok(None);
    }
    let installed_record = if matches!(ctx.feed, Feed::Preview | Feed::Alpha)
        && !releases
            .iter()
            .any(|r| r.is_listed() && r.has_asset(MANIFEST_NAME) && r.version() == Some(ctx.current_version.as_str()))
    {
        fetch_installed_release(client, &ctx.api_base, owner, repo_name, &ctx.current_version, ctx.allow_loopback_http)
            .await?
    } else {
        None
    };
    Ok(select_candidate_with_installed(&releases, installed_record.as_ref(), &ctx.current_version, ctx.feed)?.cloned())
}

fn newest_eligible_release(releases: &[ReleaseRecord], feed: Feed) -> Option<&ReleaseRecord> {
    let eligible: Vec<&ReleaseRecord> =
        releases.iter().filter(|r| r.is_listed() && r.has_asset(MANIFEST_NAME)).collect();
    match feed {
        Feed::Stable => eligible
            .into_iter()
            .filter(|r| !r.prerelease)
            .filter_map(|r| {
                let v = Version::parse(r.version()?).ok()?;
                v.pre.is_empty().then_some((v, r))
            })
            .max_by(|(a, ar), (b, br)| a.cmp_precedence(b).then_with(|| ar.published_utc().cmp(&br.published_utc())))
            .map(|(_, r)| r),
        Feed::Preview => {
            eligible.into_iter().filter(|r| !is_alpha_label(&r.tag_name)).max_by_key(|r| r.published_utc())
        }
        Feed::Alpha => eligible.into_iter().max_by_key(|r| r.published_utc()),
    }
}

pub(super) fn select_candidate_with_installed<'a>(
    releases: &'a [ReleaseRecord],
    installed_fallback: Option<&'a ReleaseRecord>,
    current_version: &str,
    feed: Feed,
) -> Result<Option<&'a ReleaseRecord>, String> {
    let Some(newest) = newest_eligible_release(releases, feed) else {
        return Ok(None);
    };
    let next_ver_str = newest.version().ok_or("candidate release has no version")?;
    if next_ver_str == current_version {
        return Ok(None);
    }
    let current =
        Version::parse(current_version).map_err(|_| format!("invalid installed version '{current_version}'"))?;
    let next =
        Version::parse(next_ver_str).map_err(|_| format!("invalid candidate release version '{next_ver_str}'"))?;

    if matches!(feed, Feed::Preview | Feed::Alpha) {
        let installed = releases
            .iter()
            .find(|r| r.is_listed() && r.has_asset(MANIFEST_NAME) && r.version() == Some(current_version))
            .or_else(|| installed_fallback.filter(|r| r.is_listed() && r.version() == Some(current_version)));
        if let Some(installed) = installed
            && let (Some(inst_at), Some(next_at)) = (installed.published_utc(), newest.published_utc())
        {
            return if next_at > inst_at { Ok(Some(newest)) } else { Ok(None) };
        }
    }

    if next.cmp_precedence(&current).is_gt() { Ok(Some(newest)) } else { Ok(None) }
}

#[cfg(test)]
pub(super) fn select_candidate<'a>(
    releases: &'a [ReleaseRecord],
    current_version: &str,
    feed: Feed,
) -> Result<Option<&'a ReleaseRecord>, String> {
    select_candidate_with_installed(releases, None, current_version, feed)
}
