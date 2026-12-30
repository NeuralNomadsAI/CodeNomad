//! Remote panel-scripts catalogue listing and verified release archive installation.

use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

use axum::{
    Extension,
    extract::{Request, State},
    http::StatusCode as Status,
    response::Response,
};
use serde::Deserialize;
use serde_json::json;

use super::super::{
    CONFLICT, DISABLED, Failure, INVALID, LIMIT, MISSING, Manifest, UNAVAILABLE, ZIP_LIMIT, digest, payload, response,
};
use super::{
    enable_by_default,
    package::{parse, valid_manifest},
    store::store_async,
};
use crate::{Shared, auth::Principal};

pub(super) const CATALOG: &str = "https://raw.githubusercontent.com/NeuralNomadsAI/CodeNomad-Panels/main/catalog.json";
pub(super) const RELEASES: &str = "https://github.com/NeuralNomadsAI/CodeNomad-Panels/releases/download";

fn valid_release_part(value: &str) -> bool {
    let bytes = value.as_bytes();
    (1..=100).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..].iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}
static FETCH: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::custom(|redirect| {
            let target = redirect.url();
            if redirect.previous().first().and_then(reqwest::Url::host_str) == Some("github.com")
                && redirect.previous().len() <= 3
                && target.scheme() == "https"
                && matches!(
                    target.host_str(),
                    Some("github.com" | "release-assets.githubusercontent.com" | "objects.githubusercontent.com")
                )
                && target.port().is_none()
                && target.username().is_empty()
                && target.password().is_none()
                && target.fragment().is_none()
            {
                redirect.follow()
            } else {
                redirect.stop()
            }
        }))
        .build()
        .expect("static client")
});

#[derive(Clone)]
pub(super) struct CatalogueSource {
    pub(super) index: Arc<str>,
    pub(super) releases: Arc<str>,
}

async fn fetch(url: &str, limit: usize) -> Result<Vec<u8>, Failure> {
    let mut response = FETCH.get(url).send().await.map_err(|_| UNAVAILABLE)?;
    if response.status() != Status::OK {
        return Err(UNAVAILABLE);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| UNAVAILABLE)? {
        if bytes.len() + chunk.len() > limit {
            return Err(LIMIT);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

#[derive(Deserialize)]
struct Entry {
    manifest: Manifest,
    #[serde(default)]
    description: String,
    digest: String,
    release: Release,
}

#[derive(Deserialize)]
struct Release {
    tag: String,
    asset: String,
}

async fn listing(source: &CatalogueSource) -> Result<Vec<Entry>, Failure> {
    #[derive(Deserialize)]
    struct Listing {
        extensions: Vec<Entry>,
    }
    let listing: Listing = serde_json::from_slice(&fetch(&source.index, 256 * 1024).await?).map_err(|_| UNAVAILABLE)?;
    Ok(listing
        .extensions
        .into_iter()
        .filter(|entry| {
            valid_manifest(&entry.manifest)
                && digest(&entry.digest)
                && valid_release_part(&entry.release.tag)
                && valid_release_part(&entry.release.asset)
        })
        .take(64)
        .collect())
}

pub(super) async fn catalog(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Extension(source): Extension<CatalogueSource>,
) -> Response {
    response(
        async {
            let (remote, local) = tokio::join!(
                listing(&source),
                super::super::scripts_integration::discover_integration_panels(&app, &principal, None),
            );
            let mut merged = local;
            match remote {
                Ok(entries) => {
                    for entry in entries {
                        if !merged.iter().any(|item| item["manifest"]["id"].as_str() == Some(entry.manifest.id.as_str()))
                        {
                            merged.push(json!({"manifest":entry.manifest,"description":entry.description,"digest":entry.digest}));
                        }
                    }
                    Ok(json!(merged))
                }
                Err(_) if !merged.is_empty() => Ok(json!(merged)),
                Err(err) => Err(err),
            }
        }
        .await,
    )
}

pub(super) async fn catalog_install(
    State(app): State<Shared>,
    Extension(principal): Extension<Principal>,
    Extension(source): Extension<CatalogueSource>,
    req: Request,
) -> Response {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Chosen {
        id: String,
        digest: String,
        /// The manifest the user reviewed. A client from before the review sends none.
        #[serde(default)]
        manifest: Option<Manifest>,
        /// The installed digest the review was opened over, `null` for a first install. A
        /// client from before the review sends none, and nothing is compared.
        #[serde(default, deserialize_with = "sent")]
        installed: Option<Option<String>>,
        acknowledged: bool,
    }
    fn sent<'de, D: serde::Deserializer<'de>>(value: D) -> Result<Option<Option<String>>, D::Error> {
        Option::<String>::deserialize(value).map(Some)
    }
    response(
        async {
            let enable = enable_by_default(&req);
            let p: Chosen = payload(req, 8192).await?;
            if !p.acknowledged
                || (enable && (p.manifest.is_none() || p.installed.is_none()))
                || !digest(&p.digest)
                || p.installed.as_ref().and_then(Option::as_deref).is_some_and(|value| !digest(value))
            {
                return Err(INVALID);
            }
            let entry = listing(&source).await?.into_iter().find(|entry| entry.manifest.id == p.id).ok_or(MISSING)?;
            if entry.digest != p.digest {
                return Err(CONFLICT);
            }
            let bytes =
                fetch(&format!("{}/{}/{}", source.releases, entry.release.tag, entry.release.asset), ZIP_LIMIT).await?;
            let mut record = parse(&app, bytes).await?;
            if principal.0.is_cancelled() {
                return Err(DISABLED);
            }
            // The catalogue names the exact bytes; their manifest must be the one it lists and
            // the one the user reviewed, or they agreed to something else.
            if record.digest != entry.digest
                || record.manifest != entry.manifest
                || p.manifest.is_some_and(|reviewed| reviewed != record.manifest)
            {
                return Err(CONFLICT);
            }
            record.enabled = enable;
            store_async(&app, record, p.installed).await
        }
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::valid_release_part;

    #[test]
    fn release_part_matches_length_and_character_boundaries() {
        let max_len = "a".repeat(100);
        let over_len = "a".repeat(101);
        for valid in ["1", "v1.2.3-rc_1", max_len.as_str()] {
            assert!(valid_release_part(valid), "{valid:?} should match");
        }
        for invalid in ["", ".tag", "-tag", "_tag", over_len.as_str(), "v1.2\n", "a/b"] {
            assert!(!valid_release_part(invalid), "{invalid:?} should not match");
        }
    }
}
