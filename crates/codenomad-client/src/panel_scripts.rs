//! Panel scripts (`/api/panel-scripts`): the right-panel extensions written in Luau that the
//! backend stores, their modules, the calls a running one makes and the online catalogue.
use crate::{
    backend::{Backend, read_json_limited},
    history::Result,
};
use serde_json::{Value, json};

const LIST_BYTES: usize = 512 * 1024;
const SOURCES_BYTES: usize = 4 * 1024 * 1024;
const CALL_BYTES: usize = 12 * 1024 * 1024;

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

    /// Installs the catalogue's `package`, the user having read its manifest over `installed`,
    /// the digest installed then (`None`: none). The backend refuses when the archive's
    /// manifest is another one, or when the installed package has changed since.
    pub async fn install_panel_script(
        &self,
        package: &Package,
        installed: Option<&str>,
    ) -> Result<()> {
        let body = json!({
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
