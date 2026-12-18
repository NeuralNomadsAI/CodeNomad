//! GitHub Releases catalog discovery, bounded HTTP download, rate-limit backoff, and single-flight refresh.

use std::{path::PathBuf, sync::Arc, time::Duration};

use reqwest::{Client, Url, header};
use serde_json::{Value, json};
use tokio::sync::{Mutex, Notify};

use super::{
    Attempt, CatalogState, INTEGRATION_CATALOG_CACHE_MS, INTEGRATION_CATALOG_MAX_BYTES, IntegrationCatalog,
    KnownCatalog, now_ms,
    parse::{parse_catalog_value, parse_utf8_json_strip_bom, valid_catalog_tag, valid_revision},
    persist::persist_catalog,
};

const INTEGRATION_CATALOG_ASSET: &str = "catalog.json";
const INTEGRATION_CATALOG_TIMEOUT_MS: u64 = 10_000;
const INTEGRATION_CATALOG_MAX_PAGES: usize = 5;
const RELEASE_LIST_MAX_BYTES: usize = 1024 * 1024;
const RATE_LIMIT_MAX_WAIT_MS: u64 = 60 * 60 * 1000;

#[derive(Clone)]
pub(super) struct Release {
    revision: String,
    asset_url: String,
}

pub(super) struct ListTag {
    pub(super) etag: String,
    pub(super) release: Option<Release>,
}

enum RefreshMatch {
    Unchanged,
    Updated(KnownCatalog),
}

/// Detached single-flight refresh holding `CatalogState::refreshing` through download and disk
/// persistence, matching TS `this.refreshing ??= this.refresh().finally(...)`.
#[allow(clippy::too_many_arguments)]
pub(super) async fn run_refresh(
    state: Arc<Mutex<CatalogState>>,
    state_file: Option<PathBuf>,
    releases_url: String,
    known_revision: Option<String>,
    cached_etag: Option<String>,
    cached_release: Option<Release>,
    notify_done: Arc<Notify>,
    events: std::sync::Weak<crate::events::Hub>,
) {
    let total_budget = Duration::from_millis(INTEGRATION_CATALOG_TIMEOUT_MS);
    let mut builder = Client::builder();
    if crate::bench::isolated_opencode() {
        builder = builder.no_proxy().redirect(reqwest::redirect::Policy::none());
    }
    let outcome = match builder.build() {
        Ok(client) => {
            tokio::time::timeout(total_budget, async {
                let (release_opt, new_tag) =
                    fetch_newest_release(&client, &releases_url, cached_etag.as_deref(), cached_release).await?;
                let Some(release) = release_opt else {
                    return Ok::<_, Option<u64>>((None, new_tag));
                };
                if known_revision.as_deref() == Some(release.revision.as_str()) {
                    return Ok((Some(RefreshMatch::Unchanged), new_tag));
                }
                let (catalog, raw_document) = download_catalog(&client, &release.asset_url).await?;
                Ok((
                    Some(RefreshMatch::Updated(KnownCatalog {
                        catalog,
                        raw_document,
                        fetched_at: crate::shared::time::now_rfc3339_millis(),
                        revision: release.revision,
                    })),
                    new_tag,
                ))
            })
            .await
        }
        Err(_) => Ok(Err(None)),
    };

    match outcome {
        Ok(Ok((Some(RefreshMatch::Updated(known)), new_tag))) => {
            if let Some(path) = state_file {
                let persist_known = known.clone();
                let _ = tokio::task::spawn_blocking(move || persist_catalog(&path, &persist_known)).await;
            }
            let mut st = state.lock().await;
            st.list_tag = new_tag;
            let fetched_at = known.fetched_at.clone();
            st.known = Some(known);
            st.attempt = Some(Attempt { at_ms: now_ms(), ok: true, until_ms: None });
            st.refreshing = None;
            if let Some(events) = events.upgrade() {
                events.publish(json!({"type":"integrations.catalogChanged","fetchedAt":fetched_at}));
            }
        }
        Ok(Ok((Some(RefreshMatch::Unchanged), new_tag))) => {
            let mut st = state.lock().await;
            st.list_tag = new_tag;
            st.attempt = Some(Attempt { at_ms: now_ms(), ok: true, until_ms: None });
            st.refreshing = None;
        }
        Ok(Ok((None, new_tag))) => {
            let mut st = state.lock().await;
            st.list_tag = new_tag;
            st.attempt = Some(Attempt { at_ms: now_ms(), ok: false, until_ms: None });
            st.refreshing = None;
        }
        Ok(Err(retry_at)) => {
            let now = now_ms();
            let mut st = state.lock().await;
            st.attempt = Some(Attempt {
                at_ms: now,
                ok: false,
                until_ms: retry_at.map(|r| r.min(now.saturating_add(RATE_LIMIT_MAX_WAIT_MS))),
            });
            st.refreshing = None;
        }
        Err(_) => {
            let mut st = state.lock().await;
            st.attempt = Some(Attempt { at_ms: now_ms(), ok: false, until_ms: None });
            st.refreshing = None;
        }
    }
    notify_done.notify_waiters();
}

fn same_origin(url: &str, origin: &str) -> bool {
    Url::parse(url).ok().is_some_and(|u| u.origin().ascii_serialization() == origin)
}

fn next_page(link: Option<&str>, origin: &str) -> Option<String> {
    for part in link?.split(',') {
        let trimmed = part.trim();
        let Some(rest) = trimmed.strip_prefix('<') else { continue };
        let Some((url, params)) = rest.split_once('>') else { continue };
        let params = params.trim();
        if let Some(after_semi) = params.strip_prefix(';')
            && after_semi.trim() == "rel=\"next\""
            && same_origin(url, origin)
        {
            return Some(url.to_owned());
        }
    }
    None
}

fn rate_limit_retry_at(headers: &header::HeaderMap, status: u16, now: u64) -> Option<u64> {
    if status != 403 && status != 429 {
        return None;
    }
    if let Some(ra) = headers.get("retry-after").and_then(|v| v.to_str().ok())
        && let Ok(secs) = ra.trim().parse::<f64>()
        && secs.is_finite()
        && secs >= 0.0
    {
        return Some(now.saturating_add((secs * 1000.0) as u64));
    }
    if headers.get("x-ratelimit-remaining").and_then(|v| v.to_str().ok()) == Some("0")
        && let Some(reset) = headers.get("x-ratelimit-reset").and_then(|v| v.to_str().ok())
        && let Ok(epoch_secs) = reset.trim().parse::<f64>()
        && epoch_secs.is_finite()
        && epoch_secs >= 0.0
    {
        return Some((epoch_secs * 1000.0) as u64);
    }
    (status == 429).then_some(now.saturating_add(INTEGRATION_CATALOG_CACHE_MS * 2))
}

fn select_catalog_release(list: &Value, api_origin: &str) -> Option<Release> {
    let items = list.as_array()?;
    let mut best: Option<(u64, Release)> = None;
    for item in items {
        let Some(obj) = item.as_object() else { continue };
        let Some(tag_name) = obj.get("tag_name").and_then(Value::as_str) else { continue };
        let Some(number) = valid_catalog_tag(tag_name) else { continue };
        if obj.get("draft").and_then(Value::as_bool) != Some(false)
            || obj.get("prerelease").and_then(Value::as_bool) != Some(false)
        {
            continue;
        }
        let Some(assets) = obj.get("assets").and_then(Value::as_array) else { continue };
        let Some(asset) =
            assets.iter().find(|a| a.get("name").and_then(Value::as_str) == Some(INTEGRATION_CATALOG_ASSET))
        else {
            continue;
        };
        let Some(asset_url) = asset.get("url").and_then(Value::as_str) else { continue };
        if !same_origin(asset_url, api_origin) {
            continue;
        }
        if let Some(size) = asset.get("size").and_then(Value::as_f64)
            && size.is_finite()
            && size > INTEGRATION_CATALOG_MAX_BYTES as f64
        {
            continue;
        }
        let Some(asset_id_f) = asset.get("id").and_then(Value::as_f64) else { continue };
        if !asset_id_f.is_finite()
            || asset_id_f.fract() != 0.0
            || !(0.0..=9_007_199_254_740_991.0).contains(&asset_id_f)
        {
            continue;
        }
        let asset_id = asset_id_f as u64;
        let Some(updated_at) = asset.get("updated_at").and_then(Value::as_str) else { continue };
        let revision = format!("{tag_name}#{asset_id}@{updated_at}");
        if !valid_revision(&revision) {
            continue;
        }
        if best.as_ref().is_none_or(|(n, _)| number > *n) {
            best = Some((number, Release { revision, asset_url: asset_url.to_owned() }));
        }
    }
    best.map(|(_, r)| r)
}

async fn read_bounded(mut resp: reqwest::Response, max_bytes: usize) -> Result<Vec<u8>, Option<u64>> {
    if resp.content_length().is_some_and(|len| len > max_bytes as u64) {
        return Err(None);
    }
    let mut buf = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|_| None)? {
        if buf.len().saturating_add(chunk.len()) > max_bytes {
            return Err(None);
        }
        buf.extend_from_slice(&chunk);
    }
    Ok(buf)
}

async fn fetch_newest_release(
    client: &Client,
    releases_url: &str,
    cached_etag: Option<&str>,
    cached_release: Option<Release>,
) -> Result<(Option<Release>, Option<ListTag>), Option<u64>> {
    let origin = Url::parse(releases_url).map_err(|_| None)?.origin().ascii_serialization();
    let mut url = Some(releases_url.to_owned());
    let mut etag: Option<String> = None;
    let mut release: Option<Release> = None;
    let mut page = 0usize;

    while let Some(current_url) = url.take() {
        if page >= INTEGRATION_CATALOG_MAX_PAGES || release.is_some() {
            break;
        }
        let mut req = client
            .get(&current_url)
            .header(header::ACCEPT, "application/vnd.github+json")
            .header(header::USER_AGENT, "CodeNomad")
            .header("x-github-api-version", "2022-11-28");
        if page == 0
            && let Some(tag) = cached_etag
        {
            req = req.header(header::IF_NONE_MATCH, tag);
        }
        let resp = req.send().await.map_err(|_| None)?;
        let status = resp.status().as_u16();
        if status == 304
            && page == 0
            && let Some(tag) = cached_etag
        {
            let kept = ListTag { etag: tag.to_owned(), release: cached_release.clone() };
            return Ok((cached_release, Some(kept)));
        }
        if status != 200 {
            return Err(rate_limit_retry_at(resp.headers(), status, now_ms()));
        }
        if page == 0 {
            etag = resp.headers().get(header::ETAG).and_then(|v| v.to_str().ok()).map(str::to_owned);
        }
        let next = next_page(resp.headers().get(header::LINK).and_then(|v| v.to_str().ok()), &origin);
        let bytes = read_bounded(resp, RELEASE_LIST_MAX_BYTES).await?;
        let json: Value = parse_utf8_json_strip_bom(&bytes).ok_or(None)?;
        release = select_catalog_release(&json, &origin);
        url = next;
        page += 1;
    }

    let list_tag =
        etag.filter(|_| release.is_none() || page == 1).map(|e| ListTag { etag: e, release: release.clone() });
    Ok((release, list_tag))
}

async fn download_catalog(client: &Client, asset_url: &str) -> Result<(IntegrationCatalog, Value), Option<u64>> {
    let resp = client
        .get(asset_url)
        .header(header::ACCEPT, "application/octet-stream")
        .header(header::USER_AGENT, "CodeNomad")
        .send()
        .await
        .map_err(|_| None)?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(rate_limit_retry_at(resp.headers(), status, now_ms()));
    }
    let bytes = read_bounded(resp, INTEGRATION_CATALOG_MAX_BYTES).await?;
    let val: Value = parse_utf8_json_strip_bom(&bytes).ok_or(None)?;
    let catalog = parse_catalog_value(&val).ok_or(None)?;
    Ok((catalog, val))
}
