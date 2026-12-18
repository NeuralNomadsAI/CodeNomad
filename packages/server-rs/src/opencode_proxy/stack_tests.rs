use super::relay;
use crate::{App, Workspace, auth::Principal, opencode::Native};
use axum::{
    Json, Router,
    body::Body,
    extract::{Request, State},
    http::{Method, StatusCode as Status, header},
    response::{IntoResponse, Response},
    routing::any,
};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct MockState {
    root: PathBuf,
    linked: PathBuf,
    prompts: AtomicUsize,
    messages: AtomicUsize,
    backgrounds: AtomicUsize,
    inboxes: AtomicUsize,
}

async fn git_run(path: &Path, args: &[&str]) {
    let output = crate::git::command(path, args).output().await.unwrap();
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
}

async fn fake_opencode(State(state): State<Arc<MockState>>, request: Request) -> Response {
    let path = request.uri().path();
    let json = |body: Value| Json(body).into_response();
    match (request.method().clone(), path) {
        (Method::GET, "/api/location") => {
            let requested = reqwest::Url::parse(&format!("http://localhost{}", request.uri()))
                .ok()
                .and_then(|url| {
                    url.query_pairs().find(|(k, _)| k == "location[directory]").map(|(_, v)| v.into_owned())
                })
                .unwrap_or_else(|| state.root.to_string_lossy().into_owned());
            json(json!({
                "directory": requested,
                "project": {"id": "project_stack_test", "directory": state.root, "canonical": state.root}
            }))
        }
        (Method::GET, "/api/worktree") => json(json!([
            {"directory": state.root},
            {"directory": state.linked}
        ])),
        (Method::POST, "/api/worktree/refresh") => Status::NO_CONTENT.into_response(),
        (Method::GET, "/api/session") => json(json!({"data": [], "cursor": {"next": null}})),
        (Method::GET, "/api/session/ses_linked") => json(json!({
            "data": {
                "id": "ses_linked",
                "projectID": "project_stack_test",
                "location": {"directory": state.linked},
                "title": "Stack Test",
                "time": {"created": 1}
            }
        })),
        (Method::GET, "/api/session/ses_linked/message") => {
            state.messages.fetch_add(1, Ordering::SeqCst);
            json(json!({"data": [], "cursor": {"next": null}}))
        }
        (Method::GET, "/api/session/ses_linked/inbox") => {
            state.inboxes.fetch_add(1, Ordering::SeqCst);
            json(json!({"data": []}))
        }
        (Method::PATCH, "/api/session/ses_linked/inbox/inb_1") => {
            state.inboxes.fetch_add(1, Ordering::SeqCst);
            json(json!({"ok": true}))
        }
        (Method::POST, "/api/session/ses_linked/background") => {
            state.backgrounds.fetch_add(1, Ordering::SeqCst);
            json(json!({"ok": true}))
        }
        (Method::PUT, "/api/session/ses_linked/environment") => Status::NO_CONTENT.into_response(),
        (Method::POST, "/api/session/ses_linked/prompt") => {
            state.prompts.fetch_add(1, Ordering::SeqCst);
            json(json!({"ok": true}))
        }
        _ => Status::NOT_IMPLEMENTED.into_response(),
    }
}

fn file_uri(path: &Path) -> String {
    reqwest::Url::from_file_path(path).unwrap().to_string()
}

#[test]
fn prompt_relay_with_http_read_fits_within_one_mib_current_thread_stack() {
    let handle = std::thread::Builder::new()
        .name("prompt-1mib-stack".into())
        .stack_size(1024 * 1024)
        .spawn(|| {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let _git = crate::git::test_git_serial().await;
                let dir = TempDir(crate::shared::test_dir("prompt-1mib-stack"));
                let root = dir.0.join("project");
                let linked = dir.0.join("review");
                std::fs::create_dir(&root).unwrap();
                git_run(&root, &["init", "--quiet"]).await;
                git_run(
                    &root,
                    &[
                        "-c",
                        "user.name=Fixture",
                        "-c",
                        "user.email=fixture@invalid",
                        "commit",
                        "--quiet",
                        "--allow-empty",
                        "-m",
                        "init",
                    ],
                )
                .await;
                git_run(&root, &["worktree", "add", "--quiet", "--detach", linked.to_str().unwrap()]).await;
                let root = dunce::canonicalize(&root).unwrap();
                let linked = dunce::canonicalize(&linked).unwrap();
                let attached = linked.join("note.txt");
                std::fs::write(&attached, "hello").unwrap();

                let mock = Arc::new(MockState {
                    root: root.clone(),
                    linked: linked.clone(),
                    prompts: AtomicUsize::new(0),
                    messages: AtomicUsize::new(0),
                    backgrounds: AtomicUsize::new(0),
                    inboxes: AtomicUsize::new(0),
                });
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let native = Native::test_connection(listener.local_addr().unwrap());
                let server = tokio::spawn({
                    let mock = Arc::clone(&mock);
                    async move {
                        axum::serve(listener, Router::new().fallback(any(fake_opencode)).with_state(mock))
                            .await
                            .unwrap()
                    }
                });

                let auth = crate::auth::Auth::new(crate::auth::Settings {
                    username: "fixture".into(),
                    password: None,
                    file: None,
                    cookie: "fixture".into(),
                    token: false,
                    managed_local: false,
                    skip: true,
                    idle: Duration::from_secs(60),
                    absolute: Duration::from_secs(60),
                })
                .unwrap();
                let (tx, _rx) = tokio::sync::mpsc::channel(1);
                let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
                    dir.0.join("config.yaml").to_str().unwrap(),
                ));
                let app = Arc::new(App::new(
                    auth,
                    0,
                    dir.0.clone(),
                    dir.0.clone(),
                    false,
                    settings,
                    Value::Null,
                    native,
                    PathBuf::new(),
                    None,
                    crate::files::watch::Watches::new(tx),
                ));
                let id = Uuid::new_v4();
                let ws = Workspace {
                    id,
                    request_id: None,
                    path: root.clone(),
                    name: None,
                    status: "running",
                    proxy_path: format!("/workspaces/{id}/instance"),
                    binary_id: PathBuf::new(),
                    binary_label: String::new(),
                    created_at: String::new(),
                    updated_at: String::new(),
                    location: json!({"directory": root}),
                    temporary: None,
                };
                app.inner.lock().unwrap().workspaces.push(ws.clone());

                let query = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("directory", linked.to_str().unwrap())
                    .finish();
                let listing = Request::builder()
                    .uri(format!("/workspaces/{id}/instance/api/session?{query}"))
                    .extension(Principal(CancellationToken::new()))
                    .body(Body::empty())
                    .unwrap();
                assert_eq!(relay(State(app.clone()), listing).await.unwrap().status(), Status::OK);

                // Verify the boxed async boundaries keep caller future sizes small in debug builds.
                {
                    let http_read_fut =
                        crate::worktrees::linked::http_read(&app, &ws, crate::worktrees::linked::ReadMode::Validated);
                    assert!(
                        std::mem::size_of_val(&http_read_fut) <= 4096,
                        "http_read future unexpectedly large: {} bytes",
                        std::mem::size_of_val(&http_read_fut)
                    );
                }

                let payload = json!({
                    "text": "check attachment",
                    "location": {"directory": linked},
                    "files": [
                        {"uri": file_uri(&attached)}
                    ]
                });
                let request = Request::builder()
                    .method(Method::POST)
                    .uri(format!("/workspaces/{id}/instance/api/session/ses_linked/prompt"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .extension(Principal(CancellationToken::new()))
                    .body(Body::from(payload.to_string()))
                    .unwrap();
                let relay_fut = relay(State(Arc::clone(&app)), request);
                assert!(
                    std::mem::size_of_val(&relay_fut) <= 4096,
                    "relay future unexpectedly large: {} bytes",
                    std::mem::size_of_val(&relay_fut)
                );
                let response = relay_fut.await.expect("prompt relay must succeed on 1 MiB stack");
                assert_eq!(response.status(), Status::OK);
                assert_eq!(mock.prompts.load(Ordering::SeqCst), 1);
                server.abort();
            });
        })
        .expect("spawn 1 MiB thread");
    handle.join().expect("prompt relay must not overflow a 1 MiB stack");
}

#[test]
fn cold_linked_directory_router_admission_fits_within_one_mib_current_thread_stack() {
    let handle = std::thread::Builder::new()
        .name("cold-router-1mib-stack".into())
        .stack_size(1024 * 1024)
        .spawn(|| {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(async {
                let _git = crate::git::test_git_serial().await;
                let dir = TempDir(crate::shared::test_dir("cold-router-1mib-stack"));
                let root = dir.0.join("project");
                let linked = dir.0.join("review");
                std::fs::create_dir(&root).unwrap();
                git_run(&root, &["init", "--quiet"]).await;
                git_run(
                    &root,
                    &[
                        "-c",
                        "user.name=Fixture",
                        "-c",
                        "user.email=fixture@invalid",
                        "commit",
                        "--quiet",
                        "--allow-empty",
                        "-m",
                        "init",
                    ],
                )
                .await;
                git_run(&root, &["worktree", "add", "--quiet", "--detach", linked.to_str().unwrap()]).await;
                let root = dunce::canonicalize(&root).unwrap();
                let linked = dunce::canonicalize(&linked).unwrap();

                let mock = Arc::new(MockState {
                    root: root.clone(),
                    linked: linked.clone(),
                    prompts: AtomicUsize::new(0),
                    messages: AtomicUsize::new(0),
                    backgrounds: AtomicUsize::new(0),
                    inboxes: AtomicUsize::new(0),
                });
                let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let native = Native::test_connection(native_listener.local_addr().unwrap());
                let native_server = tokio::spawn({
                    let mock = Arc::clone(&mock);
                    async move {
                        axum::serve(native_listener, Router::new().fallback(any(fake_opencode)).with_state(mock))
                            .await
                            .unwrap()
                    }
                });

                let auth = crate::auth::Auth::new(crate::auth::Settings {
                    username: "fixture".into(),
                    password: None,
                    file: None,
                    cookie: "fixture".into(),
                    token: false,
                    managed_local: false,
                    skip: true,
                    idle: Duration::from_secs(60),
                    absolute: Duration::from_secs(60),
                })
                .unwrap();
                let (tx, _rx) = tokio::sync::mpsc::channel(1);
                let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
                    dir.0.join("config.yaml").to_str().unwrap(),
                ));
                let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                let proxy_addr = proxy_listener.local_addr().unwrap();
                let app = Arc::new(App::new(
                    auth,
                    proxy_addr.port(),
                    dir.0.clone(),
                    dir.0.clone(),
                    false,
                    settings,
                    Value::Null,
                    native,
                    PathBuf::new(),
                    None,
                    crate::files::watch::Watches::new(tx),
                ));
                let id = Uuid::new_v4();
                let ws = Workspace {
                    id,
                    request_id: None,
                    path: root.clone(),
                    name: None,
                    status: "running",
                    proxy_path: format!("/workspaces/{id}/instance"),
                    binary_id: PathBuf::new(),
                    binary_label: String::new(),
                    created_at: String::new(),
                    updated_at: String::new(),
                    location: json!({"directory": root}),
                    temporary: None,
                };
                app.inner.lock().unwrap().workspaces.push(ws);

                let local = crate::opencode_proxy::routes()
                    .layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit))
                    .layer(axum::middleware::from_fn_with_state(app.clone(), crate::previews::admit_local))
                    .layer(axum::middleware::from_fn(crate::shared::panic_guard::catch))
                    .with_state(app.clone());
                let proxy_server = tokio::spawn(async move {
                    axum::serve(proxy_listener, local).await.unwrap();
                });

                let query = url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("directory", linked.to_str().unwrap())
                    .finish();
                let response = reqwest::Client::new()
                    .get(format!("http://{proxy_addr}/workspaces/{id}/instance/api/session?{query}"))
                    .send()
                    .await
                    .expect("cold linked-directory router request must succeed");
                assert_eq!(response.status(), reqwest::StatusCode::OK);
                let body: Value = response.json().await.unwrap();
                assert_eq!(body["data"], json!([]));

                proxy_server.abort();
                native_server.abort();
            });
        })
        .expect("spawn 1 MiB thread");
    handle.join().expect("cold router admission must not overflow a 1 MiB stack");
}

struct ColdRouterFixture {
    _dir: TempDir,
    app: Arc<App>,
    id: Uuid,
    linked: PathBuf,
    proxy_addr: std::net::SocketAddr,
    mock: Arc<MockState>,
    proxy_server: tokio::task::JoinHandle<()>,
    native_server: tokio::task::JoinHandle<()>,
}

impl ColdRouterFixture {
    async fn new(label: &str) -> Self {
        let dir = TempDir(crate::shared::test_dir(label));
        let root = dir.0.join("project");
        let linked = dir.0.join("review");
        std::fs::create_dir(&root).unwrap();
        git_run(&root, &["init", "--quiet"]).await;
        git_run(
            &root,
            &[
                "-c",
                "user.name=Fixture",
                "-c",
                "user.email=fixture@invalid",
                "commit",
                "--quiet",
                "--allow-empty",
                "-m",
                "init",
            ],
        )
        .await;
        git_run(&root, &["worktree", "add", "--quiet", "--detach", linked.to_str().unwrap()]).await;
        let root = dunce::canonicalize(&root).unwrap();
        let linked = dunce::canonicalize(&linked).unwrap();

        let mock = Arc::new(MockState {
            root: root.clone(),
            linked: linked.clone(),
            prompts: AtomicUsize::new(0),
            messages: AtomicUsize::new(0),
            backgrounds: AtomicUsize::new(0),
            inboxes: AtomicUsize::new(0),
        });
        let native_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let native = Native::test_connection(native_listener.local_addr().unwrap());
        let native_server = tokio::spawn({
            let mock = Arc::clone(&mock);
            async move {
                axum::serve(native_listener, Router::new().fallback(any(fake_opencode)).with_state(mock)).await.unwrap()
            }
        });

        let auth = crate::auth::Auth::new(crate::auth::Settings {
            username: "fixture".into(),
            password: None,
            file: None,
            cookie: "fixture".into(),
            token: false,
            managed_local: false,
            skip: true,
            idle: Duration::from_secs(60),
            absolute: Duration::from_secs(60),
        })
        .unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(1);
        let settings = crate::settings::Settings::new(crate::settings::document::Location::resolve(
            dir.0.join("config.yaml").to_str().unwrap(),
        ));
        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        let app = Arc::new(App::new(
            auth,
            proxy_addr.port(),
            dir.0.clone(),
            dir.0.clone(),
            false,
            settings,
            Value::Null,
            native,
            PathBuf::new(),
            None,
            crate::files::watch::Watches::new(tx),
        ));
        let id = Uuid::new_v4();
        let ws = Workspace {
            id,
            request_id: None,
            path: root.clone(),
            name: None,
            status: "running",
            proxy_path: format!("/workspaces/{id}/instance"),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: String::new(),
            updated_at: String::new(),
            location: json!({"directory": root}),
            temporary: None,
        };
        app.inner.lock().unwrap().workspaces.push(ws);

        let local = crate::opencode_proxy::routes()
            .layer(axum::middleware::from_fn_with_state(app.clone(), crate::auth::admit))
            .layer(axum::middleware::from_fn_with_state(app.clone(), crate::previews::admit_local))
            .layer(axum::middleware::from_fn(crate::shared::panic_guard::catch))
            .with_state(app.clone());
        let proxy_server = tokio::spawn(async move {
            axum::serve(proxy_listener, local).await.unwrap();
        });

        Self { _dir: dir, app, id, linked, proxy_addr, mock, proxy_server, native_server }
    }

    fn shutdown(self) {
        self.proxy_server.abort();
        self.native_server.abort();
    }
}

fn run_on_one_mib_stack<F, Fut>(name: &'static str, body: F)
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()>,
{
    let handle = std::thread::Builder::new()
        .name(name.into())
        .stack_size(1024 * 1024)
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
            rt.block_on(body());
        })
        .expect("spawn 1 MiB thread");
    handle.join().unwrap_or_else(|_| panic!("{name} must not overflow a 1 MiB stack"));
}

#[test]
fn cold_linked_prompt_router_fits_within_one_mib_current_thread_stack() {
    run_on_one_mib_stack("cold-prompt-router-1mib", || async {
        let fx = ColdRouterFixture::new("cold-prompt-router-1mib").await;
        let attached = fx.linked.join("note.txt");
        std::fs::write(&attached, "hello").unwrap();
        let location_header = json!({"directory": fx.linked}).to_string();
        let payload = json!({
            "text": "check attachment",
            "location": {"directory": fx.linked},
            "files": [{"uri": file_uri(&attached)}]
        });
        let response = reqwest::Client::new()
            .post(format!("http://{}/workspaces/{}/instance/api/session/ses_linked/prompt", fx.proxy_addr, fx.id))
            .header("x-codenomad-location", location_header)
            .json(&payload)
            .send()
            .await
            .expect("cold linked-worktree prompt through full router must succeed");
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(fx.mock.prompts.load(Ordering::SeqCst), 1);
        fx.shutdown();
    });
}

#[test]
fn cold_linked_message_list_router_fits_within_one_mib_current_thread_stack() {
    run_on_one_mib_stack("cold-message-list-router-1mib", || async {
        let fx = ColdRouterFixture::new("cold-message-list-router-1mib").await;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("directory", fx.linked.to_str().unwrap())
            .finish();
        let location_header = json!({"directory": fx.linked}).to_string();
        let client = reqwest::Client::new();
        let response = client
            .get(format!(
                "http://{}/workspaces/{}/instance/api/session/ses_linked/message?{query}",
                fx.proxy_addr, fx.id
            ))
            .header("x-codenomad-location", location_header)
            .send()
            .await
            .expect("cold linked-worktree message list through full router must succeed");
        assert_eq!(response.status(), reqwest::StatusCode::OK);
        assert_eq!(fx.mock.messages.load(Ordering::SeqCst), 1);

        // Also exercise cold `placement_verified` through the full router (`GET /api/session/:id`).
        crate::worktrees::linked::forget(&fx.app, fx.id);
        let session_res = client
            .get(format!("http://{}/workspaces/{}/instance/api/session/ses_linked", fx.proxy_addr, fx.id))
            .send()
            .await
            .expect("cold linked-worktree session get through full router must succeed");
        assert_eq!(session_res.status(), reqwest::StatusCode::OK);
        fx.shutdown();
    });
}

#[test]
fn cold_linked_inbox_background_router_fits_within_one_mib_current_thread_stack() {
    run_on_one_mib_stack("cold-inbox-bg-router-1mib", || async {
        let fx = ColdRouterFixture::new("cold-inbox-bg-router-1mib").await;
        let query = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("directory", fx.linked.to_str().unwrap())
            .finish();
        let location_header = json!({"directory": fx.linked}).to_string();
        let client = reqwest::Client::new();

        let bg_res = client
            .post(format!(
                "http://{}/workspaces/{}/instance/api/session/ses_linked/background?{query}",
                fx.proxy_addr, fx.id
            ))
            .header("x-codenomad-location", &location_header)
            .send()
            .await
            .expect("cold linked-worktree background route through full router must succeed");
        assert_eq!(bg_res.status(), reqwest::StatusCode::OK);
        assert_eq!(fx.mock.backgrounds.load(Ordering::SeqCst), 1);

        crate::worktrees::linked::forget(&fx.app, fx.id);
        let inbox_patch_res = client
            .patch(format!(
                "http://{}/workspaces/{}/instance/api/session/ses_linked/inbox/inb_1?{query}",
                fx.proxy_addr, fx.id
            ))
            .header("x-codenomad-location", &location_header)
            .json(&json!({"delivery": "queue"}))
            .send()
            .await
            .expect("cold linked-worktree inbox PATCH through full router must succeed");
        assert_eq!(inbox_patch_res.status(), reqwest::StatusCode::OK);

        crate::worktrees::linked::forget(&fx.app, fx.id);
        let inbox_get_res = client
            .get(format!("http://{}/workspaces/{}/instance/api/session/ses_linked/inbox?{query}", fx.proxy_addr, fx.id))
            .header("x-codenomad-location", &location_header)
            .send()
            .await
            .expect("cold linked-worktree inbox GET through full router must succeed");
        assert_eq!(inbox_get_res.status(), reqwest::StatusCode::OK);
        assert_eq!(fx.mock.inboxes.load(Ordering::SeqCst), 2);
        fx.shutdown();
    });
}
