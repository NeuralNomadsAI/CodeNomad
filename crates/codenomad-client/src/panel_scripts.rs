//! Panel scripts (`/api/panel-scripts`): the right-panel extensions written in JavaScript or
//! TypeScript (PsychoScript) that the
//! backend stores, their modules, the calls a running one makes and the online catalogue.
use crate::{
    backend::{Backend, read_bytes_limited, read_json_limited},
    history::Result,
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};

pub const ZIP_BYTES: usize = 2 * 1024 * 1024;
const LIST_BYTES: usize = 512 * 1024;
const INSPECT_BYTES: usize = 8192;
const SOURCES_BYTES: usize = 4 * 1024 * 1024;
const CALL_BYTES: usize = 12 * 1024 * 1024;
const FRAME_BYTES: usize = 16 * 1024 * 1024;

/// Binary live frame delivered by `/api/panel-scripts/{id}/viewport-frame`.
#[derive(Debug)]
pub enum ViewportFramePayload {
    /// Raw straight-alpha sRGB RGBA8 bytes (`width * height * 4`), zero base64 / zero decode.
    Rgba {
        width: u32,
        height: u32,
        seq: u64,
        bytes: Vec<u8>,
    },
    /// Encoded PNG/JPEG/WebP binary frame bytes, zero base64 over HTTP.
    Encoded {
        width: u32,
        height: u32,
        seq: u64,
        bytes: Vec<u8>,
    },
    Unavailable,
}

/// One package, installed or listed by the catalogue.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Package {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub license: String,
    pub repository: String,
    pub api_version: u64,
    pub description: String,
    pub permissions: Vec<String>,
    pub digest: String,
    pub enabled: bool,
    /// When present, this package is bundled by the named active OpenCode integration.
    pub integration_id: Option<String>,
}

/// Read-only identity of an installed Solid extension.
#[derive(Clone, Debug, Deserialize)]
pub struct SolidExtension {
    pub id: String,
    pub name: String,
    pub version: String,
    pub repository: String,
    pub digest: String,
}

impl SolidExtension {
    pub fn equivalent(&self, script: &Package) -> bool {
        self.id == script.id
            && self
                .repository
                .trim_end_matches('/')
                .eq_ignore_ascii_case(script.repository.trim_end_matches('/'))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZipError {
    Invalid,
    Manifest,
    TooLarge,
    Conflict,
    Unavailable,
}

pub fn transient_inventory_error(error: &crate::history::Error) -> bool {
    error
        .downcast_ref::<reqwest::Error>()
        .and_then(reqwest::Error::status)
        .is_none_or(|status| status.is_server_error() || matches!(status.as_u16(), 408 | 429))
}

fn encode_zip(bytes: &[u8]) -> std::result::Result<String, ZipError> {
    if bytes.len() > ZIP_BYTES {
        return Err(ZipError::TooLarge);
    }
    if bytes.is_empty() {
        return Err(ZipError::Invalid);
    }
    Ok(STANDARD.encode(bytes))
}

async fn zip_response(
    request: reqwest::RequestBuilder,
    limit: usize,
) -> std::result::Result<Value, ZipError> {
    let response = timed(request, 20)
        .send()
        .await
        .map_err(|_| ZipError::Unavailable)?;
    match response.status().as_u16() {
        200 => read_json_limited(response, limit)
            .await
            .map_err(|_| ZipError::Unavailable),
        400 => {
            let body = read_json_limited(response, INSPECT_BYTES).await.ok();
            if body.is_some_and(|body| body["error"] == "panel-extension-manifest") {
                Err(ZipError::Manifest)
            } else {
                Err(ZipError::Invalid)
            }
        }
        409 => Err(ZipError::Conflict),
        413 => Err(ZipError::TooLarge),
        _ => Err(ZipError::Unavailable),
    }
}

fn package(row: &Value) -> Option<Package> {
    let manifest = &row["manifest"];
    let text = |value: &Value| value.as_str().map(str::to_owned);
    Some(Package {
        id: text(&manifest["id"])?,
        name: text(&manifest["name"])?,
        version: text(&manifest["version"])?,
        author: text(&manifest["author"]).unwrap_or_default(),
        license: text(&manifest["license"]).unwrap_or_default(),
        repository: text(&manifest["repository"]).unwrap_or_default(),
        api_version: manifest["apiVersion"].as_u64().unwrap_or_default(),
        description: text(&row["description"]).unwrap_or_default(),
        permissions: manifest["permissions"]
            .as_array()?
            .iter()
            .filter_map(text)
            .collect(),
        digest: text(&row["digest"])?,
        enabled: row["enabled"] == true,
        integration_id: text(&row["integrationId"]),
    })
}

fn timed(request: reqwest::RequestBuilder, seconds: u64) -> reqwest::RequestBuilder {
    #[cfg(not(target_arch = "wasm32"))]
    {
        request.timeout(std::time::Duration::from_secs(seconds))
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = seconds;
        request.fetch_cache_no_store()
    }
}

impl Backend {
    fn panel_scripts_url(&self, path: &str) -> String {
        format!("{}api/panel-scripts{path}", self.base)
    }

    async fn panel_script_rows(&self, path: &str) -> Result<Vec<Package>> {
        let response = timed(self.client.get(self.panel_scripts_url(path)), 20)
            .send()
            .await?
            .error_for_status()?;
        let body = read_json_limited(response, LIST_BYTES).await?;
        Ok(body
            .as_array()
            .ok_or("unexpected panel scripts response")?
            .iter()
            .filter_map(package)
            .collect())
    }

    /// The installed packages.
    pub async fn panel_scripts(&self) -> Result<Vec<Package>> {
        self.panel_script_rows("").await
    }

    /// The packages the online catalogue lists.
    pub async fn panel_script_catalog(&self) -> Result<Vec<Package>> {
        self.panel_script_rows("/catalog").await
    }

    /// Rune panels bundled by active OpenCode integrations in this workspace.
    pub async fn panel_script_integrations(&self) -> Result<Vec<Package>> {
        if self.workspace.is_empty() {
            return Ok(Vec::new());
        }
        let response = timed(
            self.client
                .get(self.panel_scripts_url("/integrations"))
                .query(&[("instanceId", self.workspace.as_str())]),
            15,
        )
        .send()
        .await?
        .error_for_status()?;
        let body = read_json_limited(response, LIST_BYTES).await?;
        Ok(body
            .as_array()
            .ok_or("unexpected integration panel scripts response")?
            .iter()
            .filter_map(package)
            .collect())
    }

    /// Installs an explicitly reviewed panel bundled by an active OpenCode integration (disabled).
    pub async fn install_integration_panel_script(
        &self,
        integration_id: &str,
        package: &Package,
        installed: Option<&str>,
    ) -> Result<()> {
        let body = json!({
            "instanceId": self.workspace,
            "integrationId": integration_id,
            "id": package.id,
            "digest": package.digest,
            "manifest": {
                "id": package.id,
                "name": package.name,
                "version": package.version,
                "author": package.author,
                "license": package.license,
                "repository": package.repository,
                "apiVersion": package.api_version,
                "permissions": package.permissions,
            },
            "installed": installed,
            "acknowledged": true,
        });
        timed(
            self.client
                .post(self.panel_scripts_url("/integrations/install"))
                .json(&body),
            30,
        )
        .send()
        .await?
        .error_for_status()?;
        Ok(())
    }

    /// Solid extensions on the captured backend's profile that lack an installed Rune package.
    pub async fn solid_panel_extensions(&self) -> Result<Vec<SolidExtension>> {
        let response = timed(self.client.get(self.panel_scripts_url("/solid")), 20)
            .send()
            .await?
            .error_for_status()?;
        Ok(serde_json::from_value(
            read_json_limited(response, LIST_BYTES).await?,
        )?)
    }

    /// Validates a local ZIP and returns the manifest and byte digest for review.
    pub async fn inspect_panel_script_zip(
        &self,
        bytes: &[u8],
    ) -> std::result::Result<Package, ZipError> {
        let body = json!({ "archiveBase64": encode_zip(bytes)? });
        let result = zip_response(
            self.client
                .post(self.panel_scripts_url("/inspect"))
                .json(&body),
            INSPECT_BYTES,
        )
        .await?;
        package(&result).ok_or(ZipError::Unavailable)
    }

    /// Installs the exact reviewed ZIP, comparing the package installed at the time of review.
    pub async fn install_panel_script_zip(
        &self,
        bytes: &[u8],
        reviewed: &Package,
        installed: Option<&str>,
    ) -> std::result::Result<(), ZipError> {
        let body = json!({
            "archiveBase64": encode_zip(bytes)?,
            "digest": reviewed.digest,
            "installed": installed,
            "acknowledged": true,
        });
        let result = zip_response(
            self.client.post(self.panel_scripts_url("")).json(&body),
            INSPECT_BYTES,
        )
        .await?;
        if result["installed"] == true {
            Ok(())
        } else {
            Err(ZipError::Unavailable)
        }
    }

    /// Installs the catalogue's `package`, the user having read its manifest over `installed`,
    /// the digest installed then (`None`: none). The backend refuses when the archive's
    /// manifest is another one, or when the installed package has changed since.
    pub async fn install_panel_script(
        &self,
        package: &Package,
        installed: Option<&str>,
    ) -> Result<()> {
        self.install_catalog_panel_script(package, installed, None)
            .await
    }

    /// Installs the reviewed catalogue counterpart of a still-installed Solid extension.
    pub async fn install_solid_panel_script(
        &self,
        package: &Package,
        solid: &SolidExtension,
    ) -> Result<()> {
        if !solid.equivalent(package) {
            return Err("unrelated Solid extension".into());
        }
        self.install_catalog_panel_script(package, None, Some(&solid.digest))
            .await
    }

    async fn install_catalog_panel_script(
        &self,
        package: &Package,
        installed: Option<&str>,
        solid: Option<&str>,
    ) -> Result<()> {
        let mut body = json!({
            "id": package.id,
            "digest": package.digest,
            "manifest": {
                "id": package.id,
                "name": package.name,
                "version": package.version,
                "author": package.author,
                "license": package.license,
                "repository": package.repository,
                "apiVersion": package.api_version,
                "permissions": package.permissions,
            },
            "installed": installed,
            "acknowledged": true,
        });
        if let Some(solid) = solid {
            body["solidDigest"] = json!(solid);
        }
        timed(
            self.client
                .post(self.panel_scripts_url("/catalog/install"))
                .json(&body),
            40,
        )
        .send()
        .await?
        .error_for_status()?;
        Ok(())
    }

    /// Enables or disables the installed package, or removes it with `None`.
    pub async fn change_panel_script(
        &self,
        id: &str,
        digest: &str,
        enabled: Option<bool>,
    ) -> Result<()> {
        let url = self.panel_scripts_url(&format!("/{id}"));
        let request = match enabled {
            Some(enabled) => self
                .client
                .patch(url)
                .json(&json!({ "digest": digest, "enabled": enabled })),
            None => self.client.delete(url).json(&json!({ "digest": digest })),
        };
        timed(request, 20).send().await?.error_for_status()?;
        Ok(())
    }

    /// An enabled package's modules, by file name.
    pub async fn panel_script_sources(
        &self,
        id: &str,
        digest: &str,
    ) -> Result<Vec<(String, String)>> {
        let request = self
            .client
            .get(self.panel_scripts_url(&format!("/{id}/sources")))
            .query(&[("digest", digest)]);
        let body = read_json_limited(
            timed(request, 20).send().await?.error_for_status()?,
            SOURCES_BYTES,
        )
        .await?;
        let files = body["files"]
            .as_object()
            .ok_or("unexpected panel script sources")?;
        Ok(files
            .iter()
            .filter_map(|(name, text)| Some((name.clone(), text.as_str()?.to_owned())))
            .collect())
    }

    /// One method of a running package, answered by the backend under the package's permissions.
    pub async fn call_panel_script(
        &self,
        id: &str,
        digest: &str,
        method: &str,
        session: Option<&str>,
        input: Value,
    ) -> Result<Value> {
        let mut body = json!({ "instanceId": self.workspace, "digest": digest, "method": method, "input": input });
        if let Some(session) = session {
            body["sessionID"] = json!(session);
        }
        let request = self
            .client
            .post(self.panel_scripts_url(&format!("/{id}/call")))
            .json(&body);
        read_json_limited(
            timed(request, 20).send().await?.error_for_status()?,
            CALL_BYTES,
        )
        .await
    }

    /// Binary live viewport frame fetch (zero-base64 RGBA8 on local desktop or binary PNG/JPEG).
    pub async fn fetch_panel_viewport_frame(
        &self,
        id: &str,
        digest: &str,
        session: Option<&str>,
        input: Value,
        prefer_rgba: bool,
    ) -> Result<ViewportFramePayload> {
        let mut body = json!({
            "instanceId": self.workspace,
            "digest": digest,
            "input": input,
            "preferRgba": prefer_rgba,
        });
        if let Some(session) = session {
            body["sessionID"] = json!(session);
        }
        let response = timed(
            self.client
                .post(self.panel_scripts_url(&format!("/{id}/viewport-frame")))
                .json(&body),
            20,
        )
        .send()
        .await?;
        if response.status().as_u16() == 204 {
            return Ok(ViewportFramePayload::Unavailable);
        }
        let response = response.error_for_status()?;
        let header_u64 = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let format = response
            .headers()
            .get("x-frame-format")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("encoded")
            .to_owned();
        let width = header_u64("x-frame-width") as u32;
        let height = header_u64("x-frame-height") as u32;
        let seq = header_u64("x-frame-seq");
        let bytes = read_bytes_limited(response, FRAME_BYTES).await?;
        if format == "rgba8" && width > 0 && height > 0 {
            Ok(ViewportFramePayload::Rgba {
                width,
                height,
                seq,
                bytes,
            })
        } else if !bytes.is_empty() {
            Ok(ViewportFramePayload::Encoded {
                width,
                height,
                seq,
                bytes,
            })
        } else {
            Ok(ViewportFramePayload::Unavailable)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_listed_row_reads_as_a_package() {
        let row = json!({
            "manifest": { "id": "neuralnomads.design", "name": "Design", "version": "2.0.0", "author": "NeuralNomadsAI",
                "permissions": ["session.context", "session.images.read"] },
            "digest": "ab", "enabled": true, "description": "A light table",
        });
        let design = package(&row).unwrap();
        assert_eq!(
            (design.id.as_str(), design.enabled, design.permissions.len()),
            ("neuralnomads.design", true, 2)
        );
        assert_eq!(package(&json!({ "manifest": { "id": "x" } })), None);
    }
}
