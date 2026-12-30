use super::{Backend, Project, Result, Session, read_json, valid_id};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Clone, Debug)]
pub struct Member {
    pub session: Session,
    pub directory: String,
    pub parent: Option<String>,
    pub updated: u64,
    pub created: u64,
    pub archived: bool,
    pub interrupted_idle: Option<u64>,
}

pub struct InventoryPage {
    pub members: Vec<Member>,
    pub next: Option<String>,
}

/// The project selector only discovers candidates; the caller projects local families.
pub enum InventoryScope<'a> {
    Directory(&'a str),
    GlobalDirectory(&'a str),
    NativeProject(&'a str),
    Continue(&'a str),
}

impl Backend {
    pub async fn native_project(&self, project: &Project) -> Result<Option<String>> {
        let location = read_json(
            self.client
                .get(format!(
                    "{}workspaces/{}/instance/api/location",
                    self.base, project.id
                ))
                .query(&[("location[directory]", &project.path)])
                .send()
                .await?
                .error_for_status()?,
        )
        .await?;
        let location = location.get("data").unwrap_or(&location);
        if !location["directory"]
            .as_str()
            .is_some_and(crate::absolute_server_path)
        {
            return Err("invalid native project location".into());
        }
        match &location["project"]["id"] {
            Value::Null => Ok(None),
            Value::String(id) if id == "global" => Ok(None),
            Value::String(id) if valid_id(id) => Ok(Some(id.clone())),
            _ => Err("invalid native project id".into()),
        }
    }

    pub async fn session_inventory(
        &self,
        project: &Project,
        scope: InventoryScope<'_>,
    ) -> Result<InventoryPage> {
        let archive_read = self.client.begin_session_archive_read();
        let request = self.client.get(format!(
            "{}workspaces/{}/instance/api/session",
            self.base, project.id
        ));
        let request = match scope {
            InventoryScope::Directory(dir) if crate::absolute_server_path(dir) => {
                request.query(&[("directory", dir), ("limit", "200"), ("order", "desc")])
            }
            InventoryScope::GlobalDirectory(dir) if crate::absolute_server_path(dir) => request
                .query(&[
                    ("project", "global"),
                    ("directory", dir),
                    ("limit", "200"),
                    ("order", "desc"),
                ]),
            InventoryScope::NativeProject(id) if valid_id(id) && id != "global" => {
                request.query(&[("project", id), ("limit", "200"), ("order", "desc")])
            }
            InventoryScope::Continue(cursor) if !cursor.is_empty() && cursor.len() <= 65536 => {
                request.query(&[("cursor", cursor), ("limit", "200")])
            }
            _ => return Err("invalid session inventory scope".into()),
        };
        let mark = self.client.sse_hub().begin_undo_read();
        let value = read_json(request.send().await?.error_for_status()?).await?;
        let page = decode_page(&value)?;
        record_page_undo(&self.client, &project.id, &value, mark);
        record_page_archived(&self.client, &project.id, &page.members, &archive_read);
        record_page_interrupted(&self.client, &project.id, &page.members, &archive_read);
        record_page_meta(&self.client, &project.id, &page.members, &archive_read);
        Ok(page)
    }
}

/// Keeps where a staged undo cuts each listed conversation.
pub(super) fn record_page_undo(
    client: &crate::http::Http,
    project_id: &str,
    page: &Value,
    mark: u64,
) {
    for row in page["data"].as_array().into_iter().flatten() {
        if let Some(id) = row["id"].as_str() {
            let boundary = row["revert"]["messageID"]
                .as_str()
                .filter(|id| valid_id(id));
            client
                .sse_hub()
                .note_read_undo(project_id, id, boundary, mark);
        }
    }
}

pub(super) fn record_page_children(
    client: &crate::http::Http,
    project_id: &str,
    members: &[Member],
    read: &crate::http::SessionArchiveRead,
) {
    let children = members.iter().filter_map(|member| {
        let parent_id = member.parent.as_ref()?;
        if member.session.id.starts_with("ses_cn_schedule_")
            || parent_id.starts_with("ses_cn_schedule_")
            || parent_id == &member.session.id
        {
            return None;
        }
        Some(crate::http::ChildSession {
            id: member.session.id.clone(),
            title: member.session.title.clone(),
            parent_id: parent_id.clone(),
            updated: member.updated,
        })
    });
    client.record_session_children_at(project_id, read, children);
}

pub(super) fn record_page_meta(
    client: &crate::http::Http,
    project_id: &str,
    members: &[Member],
    read: &crate::http::SessionArchiveRead,
) {
    let entries = members.iter().filter_map(|member| {
        if member.session.id.starts_with("ses_cn_schedule_") {
            return None;
        }
        Some((
            member.session.id.clone(),
            member.directory.clone(),
            member.updated,
            member.created,
        ))
    });
    client.record_session_meta_at(project_id, read, entries);
}

pub(super) fn record_page_archived(
    client: &crate::http::Http,
    project_id: &str,
    members: &[Member],
    archive_read: &crate::http::SessionArchiveRead,
) {
    let entries = members.iter().filter_map(|member| {
        if member.session.id.starts_with("ses_cn_schedule_") {
            return None;
        }
        Some((member.session.id.clone(), member.archived))
    });
    client.record_archived_flags(project_id, archive_read, entries);
}

pub(super) fn record_page_interrupted(
    client: &crate::http::Http,
    project_id: &str,
    members: &[Member],
    read: &crate::http::SessionArchiveRead,
) {
    let entries = members.iter().filter_map(|member| {
        if member.session.id.starts_with("ses_cn_schedule_") {
            return None;
        }
        Some((member.session.id.clone(), member.interrupted_idle))
    });
    client.record_interrupted_outcomes(project_id, read, entries);
}

pub(super) fn decode_page(value: &Value) -> Result<InventoryPage> {
    let rows = value["data"]
        .as_array()
        .filter(|rows| rows.len() <= 200)
        .ok_or("invalid session inventory")?;
    let mut ids = HashSet::new();
    let mut members = Vec::new();
    for row in rows {
        let id = row["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or("invalid session id")?;
        if !ids.insert(id) {
            return Err("duplicate session".into());
        }
        let directory = row["location"]["directory"]
            .as_str()
            .filter(|d| crate::absolute_server_path(d))
            .ok_or("invalid session directory")?;
        if row["location"].get("workspaceID").is_some() {
            return Err("invalid session location".into());
        }
        let parent = match &row["parentID"] {
            Value::Null => None,
            Value::String(id) if valid_id(id) => Some(id.clone()),
            _ => return Err("invalid session parent".into()),
        };
        let title = row["title"].as_str().unwrap_or("");
        if title.len() > 4096 {
            return Err("oversized session title".into());
        }
        let updated = session_updated(row);
        let created = session_created(row);
        let archived = row["time"].get("archived").is_some_and(|v| !v.is_null());
        let interrupted_idle = session_interrupted_idle(row);
        members.push(Member {
            session: Session {
                id: id.into(),
                title: title.into(),
            },
            parent,
            directory: directory.into(),
            updated,
            created,
            archived,
            interrupted_idle,
        });
    }
    let cursor = match &value["cursor"] {
        Value::Null => None,
        Value::Object(cursor) => cursor.get("next"),
        _ => return Err("invalid session cursor".into()),
    };
    let next = match cursor {
        None | Some(Value::Null) => None,
        Some(Value::String(v)) if !v.is_empty() && v.len() <= 65536 => Some(v.clone()),
        _ => return Err("invalid session cursor".into()),
    };
    Ok(InventoryPage { members, next })
}

fn session_time_num(row: &Value, key: &str) -> Option<u64> {
    let time = &row["time"];
    time[key].as_u64().or_else(|| {
        time[key]
            .as_f64()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .map(|v| v as u64)
    })
}

/// Sort on `time.updated` (matching Solid `session-tree.ts`), falling back to `time.created`
/// only when `time.updated` is absent so `idle`/`busy` timestamps never perturb activity order.
pub(super) fn session_updated(row: &Value) -> u64 {
    session_time_num(row, "updated")
        .or_else(|| session_time_num(row, "created"))
        .unwrap_or(0)
}

pub(super) fn session_created(row: &Value) -> u64 {
    session_time_num(row, "created").unwrap_or(0)
}

/// Parse native `outcome == "interrupted"` idle boundary, matching Solid
/// `session-generation-recovery.ts` and `session-interruption-seen.ts`.
fn session_interrupted_idle(row: &Value) -> Option<u64> {
    let outcome = row["outcome"].as_str()?;
    if outcome != "interrupted" {
        return None;
    }
    let active_status = matches!(
        row["status"].as_str(),
        Some("busy" | "running" | "compacting" | "retrying")
    );
    if active_status
        || row["pendingPermission"].as_bool() == Some(true)
        || row["pendingForm"].as_bool() == Some(true)
        || row.get("retry").is_some_and(|v| !v.is_null())
    {
        return None;
    }
    Some(session_time_num(row, "idle").unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn decode_page_tracks_archived_and_uses_time_updated_without_idle_busy_override() {
        let payload = json!({
            "data": [
                {
                    "id": "ses-a",
                    "title": "A",
                    "parentID": null,
                    "location": { "directory": "/project" },
                    "time": { "created": 100, "updated": 200, "busy": 900, "idle": 950 }
                },
                {
                    "id": "ses-b",
                    "title": "B",
                    "parentID": "ses-a",
                    "location": { "directory": "/project" },
                    "time": { "created": 150, "archived": 500 }
                },
                {
                    "id": "ses-c",
                    "title": "C",
                    "parentID": null,
                    "location": { "directory": "/project" },
                    "time": { "updated": 250 }
                }
            ],
            "cursor": null
        });
        let page = decode_page(&payload).expect("valid inventory page");
        assert_eq!(page.members.len(), 3);
        assert_eq!(page.members[0].updated, 200);
        assert_eq!(page.members[0].created, 100);
        assert!(!page.members[0].archived);
        assert_eq!(page.members[0].interrupted_idle, None);
        assert_eq!(page.members[1].updated, 150);
        assert_eq!(page.members[1].created, 150);
        assert!(page.members[1].archived);
        assert_eq!(page.members[1].interrupted_idle, None);
        assert_eq!(page.members[2].updated, 250);
        assert_eq!(page.members[2].created, 0);
    }

    #[test]
    fn decode_page_parses_interrupted_outcome_idle_boundary() {
        let payload = json!({
            "data": [
                {
                    "id": "ses-interrupted",
                    "title": "Aborted run",
                    "parentID": null,
                    "location": { "directory": "/project" },
                    "outcome": "interrupted",
                    "status": "idle",
                    "time": { "created": 100, "updated": 200, "idle": 555 }
                },
                {
                    "id": "ses-busy-old-outcome",
                    "title": "Restarted run",
                    "parentID": null,
                    "location": { "directory": "/project" },
                    "outcome": "interrupted",
                    "status": "busy",
                    "time": { "created": 100, "updated": 300, "idle": 555 }
                },
                {
                    "id": "ses-succeeded",
                    "title": "Completed run",
                    "parentID": null,
                    "location": { "directory": "/project" },
                    "outcome": "succeeded",
                    "time": { "created": 100, "updated": 400, "idle": 600 }
                }
            ],
            "cursor": null
        });
        let page = decode_page(&payload).expect("valid inventory page");
        assert_eq!(page.members[0].interrupted_idle, Some(555));
        assert_eq!(page.members[1].interrupted_idle, None);
        assert_eq!(page.members[2].interrupted_idle, None);
    }
}
