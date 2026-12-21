use super::Usage;
use crate::{
    backend::{Backend, read_json},
    history::{Result, valid_id},
};
use serde_json::Value;
use std::collections::{HashMap, HashSet, VecDeque};

pub const FAMILY_LIMIT: usize = 1024;
const FAMILY_CONCURRENCY: usize = 8;
pub type Family = HashMap<String, FamilyMember>;

#[derive(Debug, PartialEq)]
pub struct FamilySnapshot {
    pub members: Family,
    pub complete: bool,
}

#[derive(Debug, PartialEq)]
pub struct FamilyMember {
    pub usage: Usage,
    pub model: Option<(String, String)>,
}

#[derive(Debug)]
pub enum FamilyChange {
    Usage { id: String, usage: Usage },
    Membership { id: String, parent: Option<String> },
}

impl FamilyChange {
    pub(crate) fn tracks(event: &Value) -> bool {
        matches!(
            event["type"].as_str(),
            Some(
                "session.usage.updated"
                    | "session.created"
                    | "session.forked"
                    | "session.deleted"
                    | "session.moved"
                    | "session.model.selected"
            )
        ) && event["data"]["sessionID"].as_str().is_some_and(valid_id)
    }

    pub(crate) fn decode(event: &Value) -> Option<Self> {
        let data = &event["data"];
        let id = data["sessionID"].as_str().filter(|id| valid_id(id))?;
        match event["type"].as_str()? {
            "session.usage.updated" => Some(Self::Usage {
                id: id.into(),
                usage: Usage::decode(data)?,
            }),
            "session.created"
            | "session.forked"
            | "session.deleted"
            | "session.moved"
            | "session.model.selected" => {
                let parent = data["parentID"]
                    .as_str()
                    .filter(|id| valid_id(id))
                    .map(str::to_owned);
                Some(Self::Membership {
                    id: id.into(),
                    parent,
                })
            }
            _ => None,
        }
    }
}

enum FamilyScope {
    Project(String),
    Directory(String),
    Default,
}

impl Backend {
    /// Totals only: a native child-list limit and continuation are scoped to each parent.
    pub async fn family_usage(&self) -> Result<FamilySnapshot> {
        futures_lite::future::race(self.read_family_usage(), async {
            crate::runtime::sleep(crate::http::REQUEST_TIMEOUT).await;
            Err("session family timed out".into())
        })
        .await
    }

    async fn family_scope(&self, project: &str) -> Result<FamilyScope> {
        if project == "global" {
            return Ok(FamilyScope::Default);
        }
        let worktrees = self.git_worktrees(false).await?;
        match worktrees.repository {
            crate::git::Repository::Git => Ok(FamilyScope::Project(project.to_owned())),
            crate::git::Repository::Uninitialized | crate::git::Repository::NoGit => {
                let root = worktrees
                    .trees
                    .iter()
                    .find(|tree| tree.slug == "root")
                    .ok_or("missing workspace root directory")?;
                let directory = root
                    .service_directory
                    .as_deref()
                    .unwrap_or(&root.directory)
                    .to_owned();
                Ok(FamilyScope::Directory(directory))
            }
            crate::git::Repository::Unknown => Err("inconclusive worktree inventory".into()),
        }
    }

    async fn read_family_usage(&self) -> Result<FamilySnapshot> {
        if !valid_id(&self.session) {
            return Err("invalid session family root".into());
        }
        let root = self
            .control_get(&format!("session/{}", self.session))
            .await?;
        let root = root.get("data").unwrap_or(&root);
        let project = root["projectID"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or("invalid session family project")?;
        if root["id"] != self.session {
            return Err("session family root mismatch".into());
        }
        let scope = self.family_scope(project).await?;
        let url = format!(
            "{}workspaces/{}/instance/api/session",
            self.base, self.workspace
        );
        let mut next: VecDeque<(String, Option<String>, HashSet<String>)> =
            VecDeque::from([(self.session.clone(), None, HashSet::new())]);
        let mut members = Family::new();
        let mut requests = 0usize;
        while !next.is_empty() {
            let mut batch = Vec::with_capacity(FAMILY_CONCURRENCY);
            while batch.len() < FAMILY_CONCURRENCY {
                let Some(item) = next.pop_front() else {
                    break;
                };
                requests += 1;
                if requests > 2 * FAMILY_LIMIT {
                    return Ok(FamilySnapshot {
                        members,
                        complete: false,
                    });
                }
                batch.push(item);
            }
            let fetches: Vec<_> = batch
                .iter()
                .map(|(parent, cursor, _)| {
                    let url = url.clone();
                    let client = self.client.clone();
                    let parent = parent.clone();
                    let cursor = cursor.clone();
                    let scope = &scope;
                    async move {
                        let request = client.get(&url);
                        let request = if let Some(cursor) = &cursor {
                            request.query(&[("cursor", cursor.as_str())])
                        } else {
                            let request =
                                request.query(&[("parentID", parent.as_str()), ("limit", "100")]);
                            match scope {
                                FamilyScope::Project(project) => {
                                    request.query(&[("project", project.as_str())])
                                }
                                FamilyScope::Directory(directory) => {
                                    request.query(&[("directory", directory.as_str())])
                                }
                                FamilyScope::Default => request,
                            }
                        };
                        read_json(request.send().await?.error_for_status()?).await
                    }
                })
                .collect();
            let pages = crate::runtime::join_all(fetches).await;
            for ((parent, _, mut cursors), page) in batch.into_iter().zip(pages) {
                let page = page?;
                let mut discovered = VecDeque::new();
                if !add_children(
                    &page,
                    &parent,
                    project,
                    &self.session,
                    &mut members,
                    &mut discovered,
                )? {
                    return Ok(FamilySnapshot {
                        members,
                        complete: false,
                    });
                }
                for child_id in discovered {
                    next.push_back((child_id, None, HashSet::new()));
                }
                match &page["cursor"]["next"] {
                    Value::Null => {}
                    Value::String(value)
                        if !value.is_empty()
                            && value.len() <= 65536
                            && cursors.insert(value.clone()) =>
                    {
                        next.push_front((parent, Some(value.clone()), cursors));
                    }
                    _ => return Err("invalid session family cursor".into()),
                }
            }
        }
        Ok(FamilySnapshot {
            members,
            complete: true,
        })
    }
}

fn add_children(
    page: &Value,
    parent: &str,
    project: &str,
    root: &str,
    members: &mut Family,
    next: &mut VecDeque<String>,
) -> Result<bool> {
    let rows = page["data"]
        .as_array()
        .filter(|rows| rows.len() <= 100)
        .ok_or("invalid session family page")?;
    for child in rows {
        let id = child["id"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or("invalid descendant id")?;
        if id == root || child["parentID"] != parent {
            return Err("invalid session family relationship".into());
        }
        let child_project = child["projectID"]
            .as_str()
            .filter(|id| valid_id(id))
            .ok_or("invalid session family relationship")?;
        if child_project != project {
            continue;
        }
        if id.starts_with("ses_cn_schedule_") {
            continue;
        }
        if members.contains_key(id) {
            return Err("session family continuity lost".into());
        }
        if members.len() >= FAMILY_LIMIT {
            return Ok(false);
        }
        let model = &child["model"];
        let model = model["providerID"]
            .as_str()
            .zip(model["id"].as_str())
            .filter(|(provider, id)| provider.len() <= 256 && id.len() <= 512)
            .map(|(provider, id)| (provider.into(), id.into()));
        members.insert(
            id.into(),
            FamilyMember {
                usage: Usage::decode(child).unwrap_or_default(),
                model,
            },
        );
        next.push_back(id.into());
    }
    Ok(true)
}

#[cfg(test)]
#[test]
fn a_large_family_preserves_the_bounded_prefix_as_partial() {
    use serde_json::json;
    let page = |start, count| {
        json!({"data": (start..start + count).map(|i| json!({
        "id":format!("child-{i}"), "parentID":"root","projectID":"project",
        "tokens":{"input":1}
    })).collect::<Vec<_>>()})
    };
    let mut members = Family::new();
    let mut next = VecDeque::new();
    for start in (0..1000).step_by(100) {
        assert!(
            add_children(
                &page(start, 100),
                "root",
                "project",
                "root",
                &mut members,
                &mut next
            )
            .unwrap()
        );
    }
    assert!(
        !add_children(
            &page(1000, 30),
            "root",
            "project",
            "root",
            &mut members,
            &mut next
        )
        .unwrap()
    );
    assert_eq!(members.len(), FAMILY_LIMIT);
    assert_eq!(
        members
            .values()
            .map(|member| member.usage.input)
            .sum::<u64>(),
        FAMILY_LIMIT as u64
    );
}

#[cfg(test)]
#[test]
fn family_usage_skips_cross_project_descendants_without_aborting_total() {
    use serde_json::json;
    let page = json!({
        "data": [
            {
                "id": "same-project-child",
                "parentID": "root",
                "projectID": "project",
                "tokens": { "input": 10, "reasoning": 7 }
            },
            {
                "id": "other-project-child",
                "parentID": "root",
                "projectID": "other-project",
                "tokens": { "input": 999, "reasoning": 999 }
            }
        ]
    });
    let mut members = Family::new();
    let mut next = VecDeque::new();
    assert!(add_children(&page, "root", "project", "root", &mut members, &mut next).unwrap());
    assert_eq!(members.len(), 1);
    assert_eq!(members["same-project-child"].usage.reasoning, 7);
    assert_eq!(next.len(), 1);

    // Missing or malformed projectID must still be rejected as invalid.
    for bad_project in [json!(null), json!(""), json!("bad project/id")] {
        let malformed = json!({
            "data": [{
                "id": "bad-child",
                "parentID": "root",
                "projectID": bad_project,
                "tokens": { "input": 1 }
            }]
        });
        let mut m = Family::new();
        let mut q = VecDeque::new();
        assert!(add_children(&malformed, "root", "project", "root", &mut m, &mut q).is_err());
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn family_usage_reads_interleaved_parent_cursors_concurrently() {
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop = Arc::new(AtomicBool::new(false));
    let stop_srv = stop.clone();
    let in_flight = Arc::new(AtomicUsize::new(0));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let overlap_gate = Arc::new((std::sync::Mutex::new(0usize), std::sync::Condvar::new()));
    let in_flight_srv = in_flight.clone();
    let max_in_flight_srv = max_in_flight.clone();
    let gate_srv = overlap_gate.clone();
    let worker = std::thread::spawn(move || {
        let mut conns = Vec::new();
        for incoming in listener.incoming() {
            if stop_srv.load(Ordering::SeqCst) {
                break;
            }
            let Ok(mut stream) = incoming else {
                break;
            };
            let in_flight_c = in_flight_srv.clone();
            let max_in_flight_c = max_in_flight_srv.clone();
            let gate_c = gate_srv.clone();
            conns.push(std::thread::spawn(move || {
                let wait_overlap = |gate: &(std::sync::Mutex<usize>, std::sync::Condvar)| {
                    let (lock, cv) = gate;
                    let mut arrived = lock.lock().unwrap();
                    *arrived += 1;
                    cv.notify_all();
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                    while *arrived < 2 {
                        let Some(rem) = deadline.checked_duration_since(std::time::Instant::now())
                        else {
                            break;
                        };
                        let (next, res) = cv.wait_timeout(arrived, rem).unwrap();
                        arrived = next;
                        if res.timed_out() {
                            break;
                        }
                    }
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    return;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                let first = head.lines().next().unwrap_or("");
                let body = if first.starts_with("GET /workspaces/ws1/instance/api/session/root ") {
                    json!({"data": {"id": "root", "projectID": "proj"}}).to_string()
                } else if first.starts_with("GET /api/workspaces/ws1/worktrees?fresh=false ") {
                    json!({
                        "isGitRepo": true,
                        "worktrees": [{
                            "slug": "root",
                            "directory": "/repo",
                            "serviceDirectory": "/repo"
                        }]
                    })
                    .to_string()
                } else if first.contains("parentID=root&") && first.contains("project=proj") {
                    json!({
                        "data": [
                            {"id": "p1", "parentID": "root", "projectID": "proj", "tokens": {"input": 10}},
                            {"id": "p2", "parentID": "root", "projectID": "proj", "tokens": {"input": 20}}
                        ],
                        "cursor": {}
                    })
                    .to_string()
                } else if first.contains("parentID=p1&") && !first.contains("cursor=p1-page-2") {
                    let cur = in_flight_c.fetch_add(1, Ordering::SeqCst) + 1;
                    max_in_flight_c.fetch_max(cur, Ordering::SeqCst);
                    // Synchronize with `parentID=p2&` using a bounded rendezvous so a missing
                    // second request fails the assertion instead of hanging the fixture thread.
                    wait_overlap(&gate_c);
                    in_flight_c.fetch_sub(1, Ordering::SeqCst);
                    json!({
                        "data": [
                            {"id": "g1a", "parentID": "p1", "projectID": "proj", "tokens": {"input": 3}}
                        ],
                        "cursor": {"next": "p1-page-2"}
                    })
                    .to_string()
                } else if first.contains("cursor=p1-page-2") {
                    json!({
                        "data": [
                            {"id": "g1b", "parentID": "p1", "projectID": "proj", "tokens": {"input": 4}}
                        ],
                        "cursor": {}
                    })
                    .to_string()
                } else if first.contains("parentID=p2&") {
                    let cur = in_flight_c.fetch_add(1, Ordering::SeqCst) + 1;
                    max_in_flight_c.fetch_max(cur, Ordering::SeqCst);
                    wait_overlap(&gate_c);
                    in_flight_c.fetch_sub(1, Ordering::SeqCst);
                    json!({
                        "data": [
                            {"id": "g2", "parentID": "p2", "projectID": "proj", "tokens": {"input": 5}},
                            {"id": "foreign", "parentID": "p2", "projectID": "other", "tokens": {"input": 99}}
                        ],
                        "cursor": {}
                    })
                    .to_string()
                } else {
                    json!({"data": [], "cursor": {}}).to_string()
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }));
        }
        for c in conns {
            let _ = c.join();
        }
    });

    let mut backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    backend.workspace = "ws1".into();
    backend.session = "root".into();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let snapshot = rt.block_on(backend.family_usage()).unwrap();
    assert!(snapshot.complete);
    assert!(
        max_in_flight.load(Ordering::SeqCst) >= 2,
        "parent reads for p1 and p2 must overlap concurrently in flight"
    );
    let mut ids: Vec<&str> = snapshot.members.keys().map(String::as_str).collect();
    ids.sort();
    assert_eq!(ids, ["g1a", "g1b", "g2", "p1", "p2"]);
    let total_input: u64 = snapshot.members.values().map(|m| m.usage.input).sum();
    assert_eq!(total_input, 42);

    stop.store(true, Ordering::SeqCst);
    let _ = TcpStream::connect(addr);
    let _ = worker.join();
}

#[cfg(test)]
#[test]
fn family_usage_excludes_reserved_mission_schedule_carriers_and_keeps_family_members() {
    use serde_json::json;
    let page = json!({
        "data": [
            {
                "id": "active-child",
                "parentID": "root",
                "projectID": "project",
                "tokens": { "input": 10 }
            },
            {
                "id": "ses_cn_schedule_carrier",
                "parentID": "root",
                "projectID": "project",
                "tokens": { "input": 500 }
            },
            {
                "id": "archived-child",
                "parentID": "root",
                "projectID": "project",
                "time": { "created": 2, "archived": 1700000000 },
                "tokens": { "input": 25 }
            }
        ]
    });
    let mut members = Family::new();
    let mut next = VecDeque::new();
    assert!(add_children(&page, "root", "project", "root", &mut members, &mut next).unwrap());
    let mut ids: Vec<&str> = members.keys().map(String::as_str).collect();
    ids.sort();
    assert_eq!(ids, ["active-child", "archived-child"]);
}
