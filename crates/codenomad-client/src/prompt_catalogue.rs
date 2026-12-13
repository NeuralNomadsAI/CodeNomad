use crate::{
    backend::{Backend, read_json},
    files::EntryKind,
    history::{Result, valid_id},
};
use serde_json::Value;

#[derive(Clone, Copy)]
pub enum Catalogue {
    Agents,
    Skills,
    Commands,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub id: String,
    pub name: String,
    pub description: String,
    pub primary: bool,
    pub model: Option<(String, String)>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProjectMatch {
    pub path: String,
    pub kind: EntryKind,
}

impl Backend {
    pub async fn prompt_directory(&self) -> Result<String> {
        self.prompt_location().await.map(|(directory, _)| directory)
    }

    /// Direct windows lack a project catalogue. Seed the same parent index
    /// before the session is exposed to the composer, reusing the location read.
    pub async fn direct_prompt_directory(&self) -> Result<String> {
        let (directory, row) = self.prompt_location().await?;
        self.seed_session_parents(row).await;
        Ok(directory)
    }

    pub(crate) async fn seed_session_parents(&self, mut row: Value) -> bool {
        if row["parentID"].is_null() || row["id"] != self.session {
            return row["id"] == self.session;
        }
        let mut children = Vec::new();
        let mut id = self.session.clone();
        let mut seen = std::collections::HashSet::new();
        let ancestry = async {
            while seen.insert(id.clone()) {
                let Some(parent) = row["parentID"]
                    .as_str()
                    .filter(|p| valid_id(p) && !seen.contains(*p))
                else {
                    break;
                };
                let parent = parent.to_owned();
                children.push(crate::http::ChildSession {
                    id: id.clone(),
                    parent_id: parent.clone(),
                    title: row["title"]
                        .as_str()
                        .unwrap_or_default()
                        .chars()
                        .take(512)
                        .collect(),
                    updated: row["time"]["updated"].as_u64().unwrap_or_default(),
                });
                let mut next = match self.control_get(&format!("session/{parent}")).await {
                    Ok(next) => next,
                    Err(error)
                        if error
                            .downcast_ref::<reqwest::Error>()
                            .and_then(reqwest::Error::status)
                            .is_some_and(|s| matches!(s.as_u16(), 403 | 404)) =>
                    {
                        return true;
                    }
                    Err(_) => return false,
                };
                if next["data"]["id"] != parent
                    || next["data"]["location"].get("workspaceID").is_some()
                {
                    break;
                }
                id = parent;
                row = next["data"].take();
            }
            true
        };
        let complete = crate::runtime::timeout(std::time::Duration::from_secs(10), ancestry)
            .await
            .unwrap_or(false);
        if !children.is_empty() {
            self.client
                .record_session_children(&self.workspace, children);
        }
        complete
    }

    async fn prompt_location(&self) -> Result<(String, Value)> {
        if !valid_id(&self.workspace) || !valid_id(&self.session) {
            return Err("invalid prompt catalogue session".into());
        }
        let mut response = self
            .control_get(&format!("session/{}", self.session))
            .await?;
        let location = &response["data"]["location"];
        if response["data"]["id"] != self.session || location.get("workspaceID").is_some() {
            return Err("foreign prompt catalogue session".into());
        }
        let directory = location["directory"]
            .as_str()
            .filter(|path| crate::absolute_server_path(path))
            .map(str::to_owned)
            .ok_or("invalid prompt catalogue directory")?;
        Ok((directory, response["data"].take()))
    }

    pub async fn prompt_catalogue(&self, directory: &str, kind: Catalogue) -> Result<Vec<Named>> {
        if !valid_id(&self.workspace) || !crate::absolute_server_path(directory) {
            return Err("invalid prompt catalogue scope".into());
        }
        let route = match kind {
            Catalogue::Agents => "agent",
            Catalogue::Skills => "skill",
            Catalogue::Commands => "command",
        };
        let result = read_json(
            self.client
                .get(format!(
                    "{}workspaces/{}/instance/api/{route}",
                    self.base, self.workspace
                ))
                .query(&[("location[directory]", directory)])
                .send()
                .await?
                .error_for_status()?,
        )
        .await?;
        if result["location"].get("workspaceID").is_some()
            || !result["location"]["directory"]
                .as_str()
                .is_some_and(|path| crate::same_server_path(path, directory))
        {
            return Err("foreign prompt catalogue".into());
        }
        decode(&result["data"], kind)
    }

    pub async fn prompt_files(&self, directory: &str, query: &str) -> Result<Vec<ProjectMatch>> {
        if !valid_id(&self.workspace)
            || !crate::absolute_server_path(directory)
            || query.len() > 4096
        {
            return Err("invalid prompt file scope".into());
        }
        let query = query.trim();
        if query.is_empty() || query.ends_with('/') {
            let folder = query.trim_end_matches('/');
            return Ok(self
                .files(directory, if folder.is_empty() { "." } else { folder })
                .await?
                .into_iter()
                .map(|item| ProjectMatch {
                    kind: item.kind,
                    path: item.path,
                })
                .collect());
        }
        let result = read_json(
            self.client
                .get(format!(
                    "{}api/workspaces/{}/files/search",
                    self.base, self.workspace
                ))
                .query(&[("directory", directory), ("q", query), ("limit", "100")])
                .send()
                .await?
                .error_for_status()?,
        )
        .await?;
        decode_files(&result, directory)
    }
}

pub fn resolve_agent_id<'a>(agents: &'a [Named], value: &'a str) -> &'a str {
    if let Some(exact) = agents.iter().find(|entry| entry.id == value) {
        return exact.id.as_str();
    }
    let mut matches = agents.iter().filter(|entry| entry.name == value);
    match (matches.next(), matches.next()) {
        (Some(only), None) => only.id.as_str(),
        _ => value,
    }
}

fn string<'a>(value: &'a Value, key: &str, limit: usize) -> Result<&'a str> {
    value[key]
        .as_str()
        .filter(|value| !value.is_empty() && value.encode_utf16().count() <= limit)
        .ok_or_else(|| "invalid prompt catalogue field".into())
}
fn decode(rows: &Value, kind: Catalogue) -> Result<Vec<Named>> {
    let rows = rows
        .as_array()
        .filter(|rows| rows.len() <= 4096)
        .ok_or("invalid prompt catalogue")?;
    let mut seen = std::collections::HashSet::new();
    let mut output = Vec::with_capacity(rows.len());
    for item in rows {
        if matches!(kind, Catalogue::Agents) && item["hidden"] == true {
            continue;
        }
        let (id, name) = match kind {
            Catalogue::Agents => match item.get("id") {
                Some(Value::Null) | None => {
                    let name = string(item, "name", 1024)?;
                    (name, name)
                }
                Some(_) => {
                    let id = string(item, "id", 512)?;
                    if id.trim().is_empty() {
                        return Err("invalid prompt catalogue field".into());
                    }
                    let name = match item.get("name") {
                        Some(Value::Null) | None => id,
                        Some(Value::String(s)) if s.trim().is_empty() => id,
                        Some(_) => string(item, "name", 1024)?,
                    };
                    (id, name)
                }
            },
            Catalogue::Commands => {
                let name = string(item, "name", 1024)?;
                (name, name)
            }
            Catalogue::Skills => {
                let name = string(item, "name", 1024)?;
                let id = string(item, "id", 512)?;
                (id, name)
            }
        };
        if !seen.insert(id) {
            continue;
        }
        let model = matches!(kind, Catalogue::Agents)
            .then(|| {
                let model = &item["model"];
                let model_id = model["id"]
                    .as_str()
                    .or_else(|| model["modelID"].as_str())
                    .map(str::trim)
                    .filter(|v| !v.is_empty() && v.len() <= 512)?;
                let provider_id = model["providerID"]
                    .as_str()
                    .map(str::trim)
                    .filter(|v| !v.is_empty() && v.len() <= 512)?;
                Some((provider_id.to_owned(), model_id.to_owned()))
            })
            .flatten();
        output.push(Named {
            id: id.into(),
            name: name.into(),
            description: item["description"]
                .as_str()
                .filter(|s| s.len() <= 4096)
                .unwrap_or_default()
                .into(),
            primary: matches!(kind, Catalogue::Agents)
                && matches!(item["mode"].as_str(), Some("primary" | "all")),
            model,
        });
    }
    Ok(output)
}

fn decode_files(rows: &Value, directory: &str) -> Result<Vec<ProjectMatch>> {
    let rows = rows
        .as_array()
        .filter(|rows| rows.len() <= 100)
        .ok_or("invalid prompt file results")?;
    let mut seen = std::collections::HashSet::new();
    rows.iter()
        .map(|row| {
            let path = string(row, "path", 4096)?;
            if path.contains('\0')
                || path
                    .split('/')
                    .any(|segment| matches!(segment, "" | "." | ".."))
                || !directory.starts_with('/')
                    && (path.contains('\\') || crate::absolute_server_path(path))
                || !seen.insert(path)
            {
                return Err("invalid prompt file path".into());
            }
            let kind = match row["type"].as_str() {
                Some("file") => EntryKind::File,
                Some("directory") => EntryKind::Directory,
                _ => return Err("invalid prompt file kind".into()),
            };
            Ok(ProjectMatch {
                path: path.into(),
                kind,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catalogues_project_names_and_descriptions_without_hidden_agents_or_skill_content() {
        let rows = decode(
            &json!([
                {"name":"build","mode":"primary","request":{"key":"private"},"model":{"providerID":"anthropic","id":"claude-opus"}},
                {"name":"hidden","mode":"all","hidden":true},
                {"name":"review","mode":"subagent","description":"Review changes"}
            ]),
            Catalogue::Agents,
        )
        .unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| (row.name.as_str(), row.primary, row.model.clone()))
                .collect::<Vec<_>>(),
            [
                (
                    "build",
                    true,
                    Some(("anthropic".to_owned(), "claude-opus".to_owned()))
                ),
                ("review", false, None)
            ]
        );
        let skills = decode(
            &json!([{"id":"some/id","name":"visible","content":"private"}]),
            Catalogue::Skills,
        )
        .unwrap();
        assert_eq!(skills[0].name, "visible");
        assert!(!format!("{skills:?}").contains("private"));
    }

    #[test]
    fn agents_catalogue_preserves_native_id_distinct_from_display_name() {
        let rows = decode(
            &json!([
                {"id":"build","name":"Build","mode":"primary","description":"Default coding agent"},
                {"id":"my-Custom_Agent","name":"My Custom Agent","mode":"primary"},
                {"id":"review-a","name":"Review","mode":"subagent"},
                {"id":"review-b","name":"Review","mode":"subagent"},
                {"id":"nameless","mode":"all"},
                {"id":"hidden","name":"Hidden","mode":"primary","hidden":true}
            ]),
            Catalogue::Agents,
        )
        .unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| (row.id.as_str(), row.name.as_str(), row.primary))
                .collect::<Vec<_>>(),
            [
                ("build", "Build", true),
                ("my-Custom_Agent", "My Custom Agent", true),
                ("review-a", "Review", false),
                ("review-b", "Review", false),
                ("nameless", "nameless", true),
            ]
        );
        for bad in [
            json!([{"id":"","name":"Build","mode":"primary"}]),
            json!([{"id":"   ","name":"Build","mode":"primary"}]),
            json!([{"id":42,"name":"Build","mode":"primary"}]),
        ] {
            assert!(decode(&bad, Catalogue::Agents).is_err(), "{bad}");
        }
        assert_eq!(resolve_agent_id(&rows, "build"), "build");
        assert_eq!(resolve_agent_id(&rows, "Build"), "build");
        assert_eq!(
            resolve_agent_id(&rows, "My Custom Agent"),
            "my-Custom_Agent"
        );
        // Ambiguous display name must not guess between distinct IDs.
        assert_eq!(resolve_agent_id(&rows, "Review"), "Review");
    }

    #[test]
    fn search_rejects_traversal_and_preserves_reserved_path_characters() {
        let files = |path| decode_files(&json!([{"path":path,"type":"file"}]), "D:/project");
        for path in ["../escaped", "/rooted", "D:/rooted", "a//b", r"a\b"] {
            assert!(files(path).is_err(), "{path}");
        }
        assert_eq!(files("folder/é #%.txt").unwrap()[0].path, "folder/é #%.txt");
    }
}
