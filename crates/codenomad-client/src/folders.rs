//! The connected server's folders (`GET /api/filesystem`), for choosing a project from a
//! machine whose own folder picker cannot name them: a phone, a browser.
use crate::{
    backend::{Backend, read_bytes_limited, read_json},
    history::Result,
};
use serde_json::Value;

/// A folder of the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub name: String,
    /// What [`Backend::folders`] takes to list it.
    pub path: String,
}

/// A folder created by [`Backend::create_folder`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreatedFolder {
    /// What [`Backend::folders`] takes to list the created folder.
    pub path: String,
    pub absolute_path: Option<String>,
}

/// One listed folder of the server and where to go from it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Folders {
    /// What the server spells as `metadata.currentPath` (relative in restricted mode,
    /// absolute or `"__drives__"` in unrestricted mode).
    pub current: String,
    /// Its absolute path on the server, to open it as a project. The list of a Windows
    /// server's drives has none.
    pub absolute: Option<String>,
    /// What [`Backend::folders`] takes to list its parent.
    pub parent: Option<String>,
    /// The home folder of a server that serves more than its root.
    pub home: Option<String>,
    pub folders: Vec<Folder>,
}

/// The absolute path of `relative` under the server's `root`, in the root's spelling.
fn under(root: &str, relative: &str) -> String {
    if matches!(relative, "" | "." | "./") {
        return root.into();
    }
    let separators: &[char] = if root.starts_with('/') {
        &['/']
    } else {
        &['/', '\\']
    };
    let separator = root.matches(separators).next().unwrap_or("/");
    let relative = relative
        .trim_start_matches(separators)
        .replace(separators, separator);
    if root.ends_with(separator) {
        format!("{root}{relative}")
    } else {
        format!("{root}{separator}{relative}")
    }
}

pub(crate) fn parse(reply: &Value) -> Result<Folders> {
    let text = |value: &Value, key: &str| {
        value[key]
            .as_str()
            .filter(|text| !text.is_empty())
            .map(str::to_owned)
    };
    let metadata = &reply["metadata"];
    let current = text(metadata, "currentPath").ok_or("invalid folder listing")?;
    let root = metadata["rootPath"].as_str().unwrap_or_default();
    let kind = metadata["pathKind"].as_str();
    let absolute = match kind {
        Some("drives") => None,
        Some("relative") => Some(under(root, &current)),
        _ => text(metadata, "displayPath"),
    };
    let relative_posix = kind == Some("relative") && root.starts_with('/');
    let folders = reply["entries"]
        .as_array()
        .filter(|entries| entries.len() <= 4096)
        .ok_or("invalid folder listing")?
        .iter()
        .filter(|entry| entry["type"] == "directory")
        .filter_map(|entry| {
            let name = text(entry, "name")?;
            let path = text(entry, "path")?;
            // A rewritten POSIX name could navigate to a different, nested folder.
            if relative_posix && path.rsplit('/').next() != Some(name.as_str()) {
                return None;
            }
            Some(Folder { name, path })
        })
        .collect();
    Ok(Folders {
        current,
        absolute,
        parent: text(metadata, "parentPath"),
        home: (metadata["scope"] == "unrestricted")
            .then(|| text(metadata, "homePath"))
            .flatten(),
        folders,
    })
}

pub(crate) fn parse_created(reply: &Value) -> Result<CreatedFolder> {
    let text = |key: &str| {
        reply[key]
            .as_str()
            .filter(|text| !text.is_empty() && !text.contains(char::is_control))
            .map(str::to_owned)
    };
    let path = text("path").ok_or("invalid created folder response")?;
    Ok(CreatedFolder {
        path,
        absolute_path: text("absolutePath"),
    })
}

fn extract_error_message(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed)
        && let Some(message) = value["message"]
            .as_str()
            .or_else(|| value["error"].as_str())
            .map(str::trim)
            .filter(|m| !m.is_empty() && !m.contains(char::is_control))
    {
        return Some(message.to_owned());
    }
    (!trimmed.contains(char::is_control)).then(|| trimmed.to_owned())
}

impl Backend {
    /// Lists the folders in `path`, as a [`Folder::path`] or [`Folders::parent`] spells it, or
    /// in the folder the server starts from.
    pub async fn folders(&self, path: Option<&str>) -> Result<Folders> {
        // An empty `includeFiles` is how the server is asked for folders alone.
        let mut query = vec![("includeFiles", "")];
        query.extend(path.map(|path| ("path", path)));
        let reply = read_json(
            self.client
                .get(format!("{}api/filesystem", self.base))
                .query(&query)
                .send()
                .await?
                .error_for_status()?,
        )
        .await?;
        parse(&reply)
    }

    /// Creates a folder named `name` inside `parent_path` (`POST /api/filesystem/folders`).
    pub async fn create_folder(
        &self,
        parent_path: Option<&str>,
        name: &str,
    ) -> Result<CreatedFolder> {
        let mut body = serde_json::Map::new();
        body.insert("name".into(), Value::String(name.to_owned()));
        if let Some(parent) = parent_path.filter(|p| !p.is_empty()) {
            body.insert("parentPath".into(), Value::String(parent.to_owned()));
        }
        let response = self
            .client
            .post(format!("{}api/filesystem/folders", self.base))
            .json(&Value::Object(body))
            .send()
            .await?;
        let status = response.status();
        if !status.is_success() {
            let bytes = read_bytes_limited(response, 8192).await.unwrap_or_default();
            let raw = String::from_utf8_lossy(&bytes);
            let message =
                extract_error_message(&raw).unwrap_or_else(|| format!("HTTP {}", status.as_u16()));
            return Err(message.into());
        }
        let reply = read_json(response).await?;
        parse_created(&reply)
    }
}
