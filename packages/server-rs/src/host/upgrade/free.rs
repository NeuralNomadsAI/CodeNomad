//! Free release discovery for the self-updater (github.com without the api.github.com quota):
//! the stable check follows the `releases/latest` redirect plus a status-only manifest probe,
//! and Preview|Alpha walk `releases.atom` with the same probes — zero API requests on the
//! happy path. Every miss (invalid redirect, transport error, non-matching tag, probe 404,
//! feed miss, unusable versions) falls back silently to the existing API page walk.
//!
//! The transport primitives (free client, redirect validation, status-only probes, atom
//! feed/parse, probe deadline) are the crate-shared `release_sources` module; this file
//! owns only the self-updater's discovery decisions on top of them.

use std::collections::HashMap;
use std::time::Duration;

use reqwest::Client;
use semver::Version;
use url::Url;

use super::{
    Context, Feed, MANIFEST_NAME, MANIFEST_SIG_NAME, ReleaseRecord, fetch_installed_release, fetch_releases,
    is_alpha_label, is_loopback_host, release_asset_url, tag_version,
};
pub(super) use crate::release_sources::WALK_PROBE_BUDGET;
use crate::release_sources::{FreeSources, ProbeDeadline, preview_commit_time};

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
/// `probe_budget` bounds the atom walk's aggregate probe spend (the shared
/// `WALK_PROBE_BUDGET` in production; tests inject a small value).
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
    let repo_path = format!("{owner}/{repo}");
    let Some(origin) = free_origin(api_base, allow_loopback_http) else {
        return Ok(FreeDiscovery::Miss);
    };
    let Ok(free) = FreeSources::new(origin.clone(), &format!("codenomad-rs/{current_version}")) else {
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
            &repo_path,
            current_version,
            feed,
            allow_loopback_http,
            probe_budget,
        )
        .await;
    }
    let Some(tag) = free.stable_redirect_tag(&repo_path).await else {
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
    if !free.probe_url(&manifest_url).await {
        return Ok(FreeDiscovery::Miss);
    }
    let current =
        Version::parse(current_version).map_err(|_| format!("invalid installed version '{current_version}'"))?;
    if !candidate_version.cmp_precedence(&current).is_gt() {
        return Ok(FreeDiscovery::Decided(None));
    }
    if let Some(built_at) = preview_commit_time(current_version) {
        let Some(published_at) =
            free.stable_tag_updated(&repo_path, &tag).await.and_then(|raw| raw.parse::<jiff::Timestamp>().ok())
        else {
            return Ok(FreeDiscovery::Miss);
        };
        if published_at < built_at {
            return Ok(FreeDiscovery::Decided(None));
        }
    }
    Ok(FreeDiscovery::Decided(Some(ReleaseRecord {
        tag_name: tag,
        draft: false,
        prerelease: false,
        // The stable gate never consults timestamps and the record flows straight into
        // the unchanged manifest download/verify tail, so no publication time is needed.
        published_at: None,
        assets: vec![MANIFEST_NAME.into()],
    })))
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

/// Status-only manifest probe, memoized per tag in `probed`: the channel walk and the
/// installed-window scan can both ask about the same tag (the self-up-to-date walk probes
/// the installed tag's manifest in both), and one status GET per tag is enough — a repeated
/// answer cannot differ.
async fn probe_manifest_cached(
    free: &FreeSources,
    origin: &Url,
    owner: &str,
    repo: &str,
    tag: &str,
    probed: &mut HashMap<String, bool>,
) -> bool {
    if let Some(&hit) = probed.get(tag) {
        return hit;
    }
    let present = match release_asset_url(origin.as_str(), owner, repo, tag, MANIFEST_NAME) {
        Ok(manifest_url) => free.probe_url(&manifest_url).await,
        Err(_) => false,
    };
    probed.insert(tag.to_owned(), present);
    present
}

// --- Preview|Alpha arm: the releases.atom walk ---

/// Preview|Alpha arm: walk `releases.atom` newest-first, probing each channel match's
/// manifest asset (status-only; a probe miss skips the entry, mirroring the API walk's page
/// behavior), and stop at the first complete match. The whole walk's probe spend is bounded
/// by the shared `WALK_PROBE_BUDGET`: past it no further entries are probed, and the walk
/// either uses the match it already gathered or misses to the API page walk. The installed
/// baseline comes from the feed window when the running version's tag is in it, else the
/// existing by-tag API probe; selection stays single-sourced in
/// `select_candidate_with_installed`. Any miss (fetch, parse, no channel match) → Miss →
/// the API page walk.
async fn atom_discover(
    client: &Client,
    free: &FreeSources,
    origin: &Url,
    api_base: &str,
    owner: &str,
    repo: &str,
    repo_path: &str,
    current_version: &str,
    feed: Feed,
    allow_loopback_http: bool,
    probe_budget: Duration,
) -> Result<FreeDiscovery, String> {
    let deadline = ProbeDeadline::new(probe_budget);
    let Some(entries) = free.atom_feed(repo_path).await else {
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
        if probe_manifest_cached(free, origin, owner, repo, &entry.tag, &mut probed).await {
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
        if free.probe_url(&sig_url).await {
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
        let timestamped =
            entry.updated.as_deref().and_then(|updated| updated.parse::<jiff::Timestamp>().ok()).is_some();
        if !timestamped {
            continue;
        }
        let has_manifest = probe_manifest_cached(free, origin, owner, repo, &entry.tag, &mut probed).await;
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
    if let Some(built_at) = preview_commit_time(current_version)
        && newest.published_utc().is_none_or(|next_at| next_at < built_at)
    {
        return Ok(None);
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
