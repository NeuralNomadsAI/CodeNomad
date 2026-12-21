use crate::backend::Backend;
use serde_json::json;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

struct MockServer {
    addr: std::net::SocketAddr,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl MockServer {
    fn spawn(handler: impl Fn(&str) -> (&'static str, String) + Send + Sync + 'static) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_srv = stop.clone();
        let handler = Arc::new(handler);
        let handle = std::thread::spawn(move || {
            for incoming in listener.incoming() {
                if stop_srv.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = incoming else {
                    break;
                };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                if n == 0 {
                    continue;
                }
                let head = String::from_utf8_lossy(&buf[..n]);
                let first = head.lines().next().unwrap_or("");
                let (status, body) = handler(first);
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        Self {
            addr,
            stop,
            handle: Some(handle),
        }
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.addr);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn test_backend(addr: std::net::SocketAddr, session: &str) -> Backend {
    let mut backend = Backend::unauthenticated(&format!("http://{addr}")).unwrap();
    backend.workspace = "ws1".into();
    backend.session = session.into();
    backend
}

#[test]
fn non_git_workspace_with_native_project_id_uses_exact_service_directory_without_project_query() {
    let requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let reqs_srv = requests.clone();
    let server = MockServer::spawn(move |first| {
        reqs_srv.lock().unwrap().push(first.to_owned());
        if first.starts_with("GET /workspaces/ws1/instance/api/session/ses_short ") {
            (
                "200 OK",
                json!({
                    "data": {
                        "id": "ses_short",
                        "projectID": "synthetic_project",
                        "location": { "directory": "C:/plain-dir" }
                    }
                })
                .to_string(),
            )
        } else if first.starts_with("GET /api/workspaces/ws1/worktrees?fresh=false ") {
            (
                "200 OK",
                json!({
                    "isGitRepo": false,
                    "worktrees": [{
                        "slug": "root",
                        "kind": "root",
                        "directory": "C:\\plain-dir",
                        "serviceDirectory": "C:/plain-dir"
                    }]
                })
                .to_string(),
            )
        } else if first.contains("/instance/api/session?") && first.contains("project=") {
            (
                "403 Forbidden",
                json!({"error": "Session list does not belong to workspace"}).to_string(),
            )
        } else if first.contains("parentID=ses_short&limit=100&directory=C%3A%2Fplain-dir ") {
            (
                "200 OK",
                json!({
                    "data": [
                        {
                            "id": "ses_child_1",
                            "parentID": "ses_short",
                            "projectID": "synthetic_project",
                            "tokens": { "input": 12 }
                        },
                        {
                            "id": "ses_other_proj",
                            "parentID": "ses_short",
                            "projectID": "foreign_project",
                            "tokens": { "input": 999 }
                        }
                    ],
                    "cursor": { "next": "dir-page-2" }
                })
                .to_string(),
            )
        } else if first.contains("cursor=dir-page-2 ") {
            (
                "200 OK",
                json!({
                    "data": [{
                        "id": "ses_child_2",
                        "parentID": "ses_short",
                        "projectID": "synthetic_project",
                        "tokens": { "input": 8 }
                    }],
                    "cursor": {}
                })
                .to_string(),
            )
        } else if first.contains("parentID=ses_child_1&limit=100&directory=C%3A%2Fplain-dir ")
            || first.contains("parentID=ses_child_2&limit=100&directory=C%3A%2Fplain-dir ")
        {
            ("200 OK", json!({"data": [], "cursor": {}}).to_string())
        } else {
            (
                "404 Not Found",
                json!({"error": "unexpected request"}).to_string(),
            )
        }
    });

    let backend = test_backend(server.addr, "ses_short");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let snapshot = rt
        .block_on(backend.family_usage())
        .expect("non-Git folder with native projectID must succeed via exact root directory");
    assert!(snapshot.complete);
    let mut ids: Vec<&str> = snapshot.members.keys().map(String::as_str).collect();
    ids.sort();
    assert_eq!(ids, ["ses_child_1", "ses_child_2"]);
    assert_eq!(
        snapshot
            .members
            .values()
            .map(|m| m.usage.input)
            .sum::<u64>(),
        20
    );

    let seen = requests.lock().unwrap().clone();
    assert!(
        seen.iter().all(|line| !line.contains("project=")),
        "non-Git family_usage must never send project= query: {seen:?}"
    );
}

#[test]
fn git_unavailable_workspace_uses_exact_root_directory() {
    let requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let reqs_srv = requests.clone();
    let server = MockServer::spawn(move |first| {
        reqs_srv.lock().unwrap().push(first.to_owned());
        if first.starts_with("GET /workspaces/ws1/instance/api/session/ses_nogit ") {
            (
                "200 OK",
                json!({"data": {"id": "ses_nogit", "projectID": "proj_dir"}}).to_string(),
            )
        } else if first.starts_with("GET /api/workspaces/ws1/worktrees?fresh=false ") {
            (
                "200 OK",
                json!({
                    "gitAvailable": false,
                    "worktrees": [{
                        "slug": "root",
                        "kind": "root",
                        "directory": "/srv/plain",
                        "serviceDirectory": "/srv/plain",
                        "directoryOnly": true
                    }]
                })
                .to_string(),
            )
        } else if first.contains("parentID=ses_nogit&limit=100&directory=%2Fsrv%2Fplain ") {
            ("200 OK", json!({"data": [], "cursor": {}}).to_string())
        } else {
            ("403 Forbidden", json!({"error": "unexpected"}).to_string())
        }
    });

    let backend = test_backend(server.addr, "ses_nogit");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let snapshot = rt.block_on(backend.family_usage()).unwrap();
    assert!(snapshot.complete);
    assert!(snapshot.members.is_empty());
    let seen = requests.lock().unwrap().clone();
    assert!(seen.iter().all(|line| !line.contains("project=")));
}

#[test]
fn git_workspace_keeps_project_scope_for_linked_worktree_children_and_never_falls_back_on_403() {
    let requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let reqs_srv = requests.clone();
    let forbid_project = Arc::new(AtomicBool::new(false));
    let forbid_srv = forbid_project.clone();
    let server = MockServer::spawn(move |first| {
        reqs_srv.lock().unwrap().push(first.to_owned());
        if first.starts_with("GET /workspaces/ws1/instance/api/session/ses_git ") {
            (
                "200 OK",
                json!({"data": {"id": "ses_git", "projectID": "proj_git"}}).to_string(),
            )
        } else if first.starts_with("GET /api/workspaces/ws1/worktrees?fresh=false ") {
            (
                "200 OK",
                json!({
                    "isGitRepo": true,
                    "worktrees": [
                        {"slug": "root", "directory": "/repo", "serviceDirectory": "/repo"},
                        {"slug": "wt-1", "directory": "/repo/.wt/1", "serviceDirectory": "/repo/.wt/1"}
                    ]
                })
                .to_string(),
            )
        } else if first.contains("parentID=ses_git&limit=100&project=proj_git ") {
            if forbid_srv.load(Ordering::SeqCst) {
                (
                    "403 Forbidden",
                    json!({"error": "Session list does not belong to workspace"}).to_string(),
                )
            } else {
                (
                    "200 OK",
                    json!({
                        "data": [{
                            "id": "ses_wt_child",
                            "parentID": "ses_git",
                            "projectID": "proj_git",
                            "location": { "directory": "/repo/.wt/1" },
                            "tokens": { "input": 33 }
                        }],
                        "cursor": {}
                    })
                    .to_string(),
                )
            }
        } else if first.contains("parentID=ses_wt_child&limit=100&project=proj_git ") {
            ("200 OK", json!({"data": [], "cursor": {}}).to_string())
        } else {
            ("404 Not Found", json!({"error": "unexpected"}).to_string())
        }
    });

    let backend = test_backend(server.addr, "ses_git");
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let snapshot = rt.block_on(backend.family_usage()).unwrap();
    assert!(snapshot.complete);
    assert_eq!(snapshot.members["ses_wt_child"].usage.input, 33);
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .filter(|line| line.contains("/instance/api/session?"))
            .all(|line| line.contains("project=proj_git") && !line.contains("directory="))
    );

    // A 403 on project-scoped session list must fail immediately with zero directory fallback.
    requests.lock().unwrap().clear();
    forbid_project.store(true, Ordering::SeqCst);
    assert!(rt.block_on(backend.family_usage()).is_err());
    let after_403 = requests.lock().unwrap().clone();
    let session_list_calls: Vec<_> = after_403
        .iter()
        .filter(|line| line.contains("/instance/api/session?"))
        .collect();
    assert_eq!(
        session_list_calls.len(),
        1,
        "403 must never trigger a directory fallback retry: {after_403:?}"
    );
    assert!(session_list_calls[0].contains("project=proj_git"));
}

#[test]
fn unknown_worktree_repository_fails_closed_and_global_project_skips_worktrees_probe() {
    let requests = Arc::new(Mutex::new(Vec::<String>::new()));
    let reqs_srv = requests.clone();
    let server = MockServer::spawn(move |first| {
        reqs_srv.lock().unwrap().push(first.to_owned());
        if first.starts_with("GET /workspaces/ws1/instance/api/session/ses_unknown ") {
            (
                "200 OK",
                json!({"data": {"id": "ses_unknown", "projectID": "proj_x"}}).to_string(),
            )
        } else if first.starts_with("GET /api/workspaces/ws1/worktrees?fresh=false ") {
            (
                "200 OK",
                json!({
                    "worktrees": [{"slug": "root", "directory": "/plain"}]
                })
                .to_string(),
            )
        } else if first.starts_with("GET /workspaces/ws1/instance/api/session/ses_global ") {
            (
                "200 OK",
                json!({"data": {"id": "ses_global", "projectID": "global"}}).to_string(),
            )
        } else if first.contains("parentID=ses_global&limit=100 ") {
            ("200 OK", json!({"data": [], "cursor": {}}).to_string())
        } else {
            ("404 Not Found", json!({"error": "unexpected"}).to_string())
        }
    });

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    // Repository::Unknown fails closed without issuing any session-list query.
    let unknown_backend = test_backend(server.addr, "ses_unknown");
    assert!(rt.block_on(unknown_backend.family_usage()).is_err());
    assert!(
        requests
            .lock()
            .unwrap()
            .iter()
            .all(|line| !line.contains("/instance/api/session?"))
    );

    // Legacy projectID == "global" skips /worktrees and queries without project= or directory=.
    requests.lock().unwrap().clear();
    let global_backend = test_backend(server.addr, "ses_global");
    let snap = rt.block_on(global_backend.family_usage()).unwrap();
    assert!(snap.complete);
    let seen = requests.lock().unwrap().clone();
    assert!(seen.iter().all(|line| !line.contains("/worktrees")));
    assert!(
        seen.iter()
            .any(|line| line.contains("parentID=ses_global&limit=100 "))
    );
}
