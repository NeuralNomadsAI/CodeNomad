use std::{
    path::Path,
    process::Command as StdCommand,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::Path as RoutePath,
    http::{HeaderMap, StatusCode as Status, header},
    routing::{get, post},
};
use reqwest::Client;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{PROOF, credentials::saved_origin, routes, ssh};
use crate::{App, Shared, Workspace, auth, files, opencode, settings, settings::Kind};

fn test_auth() -> auth::Auth {
    auth::Auth::new(auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "cn".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap()
}

fn build_relay_host(directory: &Path, port: u16, peer: std::net::SocketAddr) -> (Shared, Value) {
    let settings =
        settings::Settings::new(settings::document::Location::resolve(directory.join("config.yaml").to_str().unwrap()));
    let expected = json!({"baseUrl":"http://far.example:9987","skipTlsVerify":false,"ssh":{"host":"fixture"}});
    let profile = json!({"id":"build","baseUrl":expected["baseUrl"],"ssh":expected["ssh"]});
    assert!(settings.patch(Kind::State, "ui", &json!({"remoteServers":[profile]})).is_ok());
    let (tx, _) = tokio::sync::mpsc::channel(1);
    let app = Arc::new(App::new(
        test_auth(),
        port,
        directory.to_owned(),
        directory.to_owned(),
        false,
        settings,
        json!({"serverId":"host-fixture"}),
        opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        std::path::PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ));
    let dest = saved_origin(&app, "build").unwrap();
    let forward = Arc::new(ssh::tests::fixture(dest.origin.clone(), "ready", Some(peer)));
    app.previews.owners.tunnels.lock().unwrap().insert("build".into(), (dest, forward));
    (app, expected)
}

async fn connect_saved_relay(client: &Client, host_base: &str, expected: &Value) -> (String, String) {
    let connected = client
        .post(format!("{host_base}/api/remote-servers/build/connect"))
        .header(header::ORIGIN, host_base)
        .json(&json!({"expected": expected}))
        .send()
        .await
        .unwrap();
    assert_eq!(connected.status(), Status::OK);
    let proof = connected.headers()[PROOF].to_str().unwrap().to_owned();
    (format!("{host_base}/api/backends/build"), proof)
}

fn raw_git_stdin(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Vec<u8> {
    use std::io::Write as _;
    let mut cmd = StdCommand::new("git");
    cmd.arg("-C").arg(dir).args(args);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().to_ascii_uppercase().starts_with("GIT_") {
            cmd.env_remove(key);
        }
    }
    cmd.env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    if stdin.is_some() {
        cmd.stdin(std::process::Stdio::piped());
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(bytes) = stdin {
        child.stdin.take().unwrap().write_all(bytes).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

struct CalendarRpcState {
    total: usize,
    order_char: char,
    paused_index: Option<usize>,
    revision_bump: u64,
}

impl CalendarRpcState {
    fn order(&self) -> String {
        self.order_char.to_string().repeat(43)
    }

    fn doc(&self, root: &Path, idx: usize) -> Value {
        let paused = self.paused_index == Some(idx);
        let revision = if paused { 1 + self.revision_bump } else { 1 };
        json!({
            "id": format!("msn_{idx:02}"),
            "projectID": "proj_1",
            "projectCanonical": root,
            "title": format!("Calendar {idx:02}"),
            "objective": "Review open changes",
            "status": if paused { "paused" } else { "idle" },
            "revision": revision,
            "runs": [],
            "schedules": [{
                "id": format!("cal:cal_{idx:02}"),
                "enabled": true,
                "automationID": format!("aut_{idx:02}"),
                "trigger": {"type": "cron", "cron": "0 9 * * *", "tz": "UTC"}
            }]
        })
    }
}

/// Real product-limit parity test (50 vs 51 Mission calendars, degenerate offset=total rejection,
/// and page-2 order expiration after a mutation without replaying the mutation) across both direct
/// and saved-server relay access.
#[tokio::test]
async fn direct_and_saved_relay_calendar_parity_at_real_50_and_51_limit_and_expired_order() {
    let directory = crate::shared::test_dir("relay-calendar-50-51");
    let workspace_dir = directory.join("workspace");
    std::fs::create_dir_all(&workspace_dir).unwrap();
    let root = dunce::canonicalize(&workspace_dir).unwrap();

    let state =
        Arc::new(Mutex::new(CalendarRpcState { total: 50, order_char: 'a', paused_index: None, revision_bump: 0 }));
    let control_calls = Arc::new(AtomicUsize::new(0));
    let rpc_state = Arc::clone(&state);
    let rpc_controls = Arc::clone(&control_calls);
    let rpc_root = root.clone();
    let loc_root = root.clone();

    let fake_opencode = Router::new()
        .route(
            "/api/location",
            get(move || {
                let loc = loc_root.clone();
                async move { Json(json!({"directory": loc, "project": {"id": "proj_1", "canonical": loc}})) }
            }),
        )
        .route(
            "/api/plugin",
            get(|| async { Json(json!({"data": [{"id": "codenomad.missions", "state": {"status": "active"}}]})) }),
        )
        .route("/api/experimental/automation", get(|| async { Json(json!({"data": []})) }))
        .route(
            "/api/rpc/codenomad.missions/{method}",
            post(move |RoutePath(method): RoutePath<String>, Json(body): Json<Value>| {
                let mut guard = rpc_state.lock().unwrap();
                let output = match method.as_str() {
                    "inventory" => {
                        let offset = body["input"]["offset"].as_u64().unwrap_or(0) as usize;
                        if let Some(target_id) = body["input"]["missionID"].as_str() {
                            let rows: Vec<Value> = (0..guard.total)
                                .map(|i| guard.doc(&rpc_root, i))
                                .filter(|doc| doc["id"] == target_id)
                                .collect();
                            json!({"order": guard.order(), "total": rows.len(), "missions": rows})
                        } else {
                            let end = (offset + 50).min(guard.total);
                            let rows: Vec<Value> = if offset < guard.total {
                                (offset..end).map(|i| guard.doc(&rpc_root, i)).collect()
                            } else {
                                vec![]
                            };
                            json!({"order": guard.order(), "total": guard.total, "missions": rows})
                        }
                    }
                    "control" => {
                        rpc_controls.fetch_add(1, Ordering::SeqCst);
                        let target_id = body["input"]["missionID"].as_str().unwrap();
                        let idx: usize = target_id.strip_prefix("msn_").unwrap().parse().unwrap();
                        let action = body["input"]["action"].as_str().unwrap();
                        guard.revision_bump += 1;
                        guard.paused_index = if action == "pause" { Some(idx) } else { None };
                        let doc = guard.doc(&rpc_root, idx);
                        json!({"affectedIDs": [target_id], "mission": doc})
                    }
                    other => panic!("unexpected Mission RPC {other}"),
                };
                async move { Json(json!({"output": output})) }
            }),
        );
    let opencode_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let opencode_addr = opencode_listener.local_addr().unwrap();
    let opencode_task = tokio::spawn(async move { axum::serve(opencode_listener, fake_opencode).await.unwrap() });

    let wid = Uuid::new_v4();
    let upstream_settings = settings::Settings::new(settings::document::Location::resolve(
        directory.join("upstream-config.yaml").to_str().unwrap(),
    ));
    let (tx, _) = tokio::sync::mpsc::channel(1);
    let mut upstream_app = App::new(
        test_auth(),
        0,
        directory.clone(),
        root.clone(),
        false,
        upstream_settings,
        json!({"serverId": "fake-ssh"}),
        opencode::Native::test_connection(opencode_addr),
        std::path::PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    );
    upstream_app.mission_reads = true;
    upstream_app.inner.lock().unwrap().workspaces.push(Workspace {
        id: wid,
        path: root.clone(),
        location: json!({"directory": root}),
        status: "ready",
        name: None,
        request_id: None,
        temporary: None,
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: std::path::PathBuf::new(),
        binary_label: String::new(),
        created_at: "1".into(),
        updated_at: "1".into(),
    });
    let upstream_router = crate::missions::routes()
        .route("/api/meta", get(|| async { Json(json!({"serverId": "fake-ssh", "capabilities": []})) }))
        .route("/api/auth/status", get(|| async { Json(json!({"authenticated": true})) }))
        .with_state(Arc::new(upstream_app));
    let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move { axum::serve(upstream_listener, upstream_router).await.unwrap() });

    let host_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host_addr = host_listener.local_addr().unwrap();
    let (relay_app, expected) = build_relay_host(&directory, host_addr.port(), upstream_addr);
    let host_router = routes()
        .layer(axum::middleware::from_fn_with_state(relay_app.clone(), auth::admit))
        .with_state(relay_app.clone());
    let host_task = tokio::spawn(async move { axum::serve(host_listener, host_router).await.unwrap() });

    let client = Client::builder().no_proxy().timeout(Duration::from_secs(10)).build().unwrap();
    let (relay_base, relay_proof) = connect_saved_relay(&client, &format!("http://{host_addr}"), &expected).await;
    let direct_base = format!("http://{upstream_addr}");

    for (label, base, proof_opt) in
        [("direct", direct_base.as_str(), None), ("saved-relay", relay_base.as_str(), Some(relay_proof.as_str()))]
    {
        let calendars_path = format!("{base}/api/workspaces/{wid}/missions/calendars");
        let send_get = |url: String| {
            let mut req = client.get(url);
            if let Some(p) = proof_opt {
                req = req.header(PROOF, p);
            }
            req.send()
        };
        let send_post = |url: String| {
            let mut req = client.post(url);
            if let Some(p) = proof_opt {
                req = req.header(PROOF, p);
            }
            req.send()
        };

        // 1. Real limit = 50 calendars -> complete single page without `window`.
        {
            let mut g = state.lock().unwrap();
            g.total = 50;
            g.order_char = 'a';
            g.paused_index = None;
        }
        let res = send_get(calendars_path.clone()).await.unwrap();
        assert_eq!(res.status(), Status::OK, "{label} 50");
        let body: Value = res.json().await.unwrap();
        assert_eq!(body["calendars"].as_array().unwrap().len(), 50, "{label} 50 len");
        assert!(body.get("window").is_none(), "{label} 50 must omit window");

        // Degenerate offset == total (50 == 50) with matching order must fail closed with 503.
        let order_a = "a".repeat(43);
        let degen = send_get(format!("{calendars_path}?offset=50&order={order_a}")).await.unwrap();
        assert_eq!(degen.status(), Status::SERVICE_UNAVAILABLE, "{label} offset==total");
        assert_eq!(degen.json::<Value>().await.unwrap()["code"], "calendar-unavailable");

        // 2. Real limit + 1 = 51 calendars -> 2 pages (0..50, then 50..51).
        state.lock().unwrap().total = 51;
        let p1 = send_get(calendars_path.clone()).await.unwrap();
        assert_eq!(p1.status(), Status::OK, "{label} 51 p1");
        let b1: Value = p1.json().await.unwrap();
        assert_eq!(b1["calendars"].as_array().unwrap().len(), 50);
        assert_eq!(b1["window"], json!({"order": order_a, "offset": 0, "end": 50, "total": 51}));

        let p2 = send_get(format!("{calendars_path}?offset=50&order={order_a}")).await.unwrap();
        assert_eq!(p2.status(), Status::OK, "{label} 51 p2");
        let b2: Value = p2.json().await.unwrap();
        assert_eq!(b2["calendars"].as_array().unwrap().len(), 1);
        assert_eq!(b2["calendars"][0]["id"], "cal_50");
        assert_eq!(b2["window"], json!({"order": order_a, "offset": 50, "end": 51, "total": 51}));

        // 3. Pause cal_50 (located on page 2!) + order expires before page 2 -> restart GET only (1 mutation total).
        let before_controls = control_calls.load(Ordering::SeqCst);
        let paused = send_post(format!("{calendars_path}/cal_50/pause")).await.unwrap();
        assert_eq!(paused.status(), Status::OK, "{label} pause cal_50");
        let paused_p1: Value = paused.json().await.unwrap();
        assert_eq!(control_calls.load(Ordering::SeqCst), before_controls + 1, "{label} exactly 1 mutation");
        assert_eq!(paused_p1["window"], json!({"order": order_a, "offset": 0, "end": 50, "total": 51}));

        // Order expires before page 2 is fetched.
        state.lock().unwrap().order_char = 'b';
        let stale = send_get(format!("{calendars_path}?offset=50&order={order_a}")).await.unwrap();
        assert_eq!(stale.status(), Status::SERVICE_UNAVAILABLE, "{label} stale order");
        assert_eq!(stale.json::<Value>().await.unwrap()["code"], "calendar-unavailable");

        // Restart only the GET read from offset 0 -> complete 51 rows with cal_50 paused, no second mutation.
        let order_b = "b".repeat(43);
        let r1 = send_get(calendars_path.clone()).await.unwrap().json::<Value>().await.unwrap();
        assert_eq!(r1["window"], json!({"order": order_b, "offset": 0, "end": 50, "total": 51}));
        let r2 = send_get(format!("{calendars_path}?offset=50&order={order_b}"))
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap();
        assert_eq!(r2["calendars"][0]["id"], "cal_50");
        assert_eq!(r2["calendars"][0]["paused"], true);
        assert_eq!(control_calls.load(Ordering::SeqCst), before_controls + 1, "{label} no double mutation on restart");
    }

    assert!(relay_app.previews.close().await);
    host_task.abort();
    upstream_task.abort();
    opencode_task.abort();
    let _ = std::fs::remove_dir_all(directory);
}

/// Real product-limit parity test at `MAX_STATUS_ENTRIES` (8 192 complete vs 8 193 truncated)
/// across both direct and saved-server relay access against a real Git repository.
#[tokio::test]
async fn direct_and_saved_relay_git_status_parity_at_real_8192_and_8193_limit() {
    const MAX_STATUS_ENTRIES: usize = 8192;
    const TRUNCATED: &str = "x-codenomad-git-status-truncated";
    const LIMIT: &str = "x-codenomad-git-status-limit";

    let _serial = crate::git::test_git_serial().await;
    let directory = crate::shared::test_dir("relay-git-8192-8193");
    let repo_dir = directory.join("repo");
    std::fs::create_dir_all(&repo_dir).unwrap();
    raw_git_stdin(&repo_dir, &["init", "-q"], None);
    raw_git_stdin(&repo_dir, &["config", "user.name", "test"], None);
    raw_git_stdin(&repo_dir, &["config", "user.email", "test@example.com"], None);
    std::fs::write(repo_dir.join("base.txt"), "v1\n").unwrap();
    raw_git_stdin(&repo_dir, &["add", "base.txt"], None);
    raw_git_stdin(&repo_dir, &["commit", "-q", "-m", "initial"], None);

    let blob = String::from_utf8(raw_git_stdin(&repo_dir, &["hash-object", "-w", "--stdin"], Some(b""))).unwrap();
    let blob = blob.trim().to_owned();
    let mut entries = String::with_capacity(MAX_STATUS_ENTRIES * 64);
    for i in 0..MAX_STATUS_ENTRIES {
        use std::fmt::Write as _;
        let _ = writeln!(entries, "100644 {blob}\tf{i:04}.txt");
    }
    raw_git_stdin(&repo_dir, &["update-index", "--index-info"], Some(entries.as_bytes()));
    let root = dunce::canonicalize(&repo_dir).unwrap();

    let loc_root = root.clone();
    let wt_root = root.clone();
    let fake_opencode = Router::new()
        .route(
            "/api/location",
            get(move || {
                let loc = loc_root.clone();
                async move {
                    Json(json!({"directory": loc, "project": {"id": "proj_git", "directory": loc, "canonical": loc}}))
                }
            }),
        )
        .route(
            "/api/worktree",
            get(move || {
                let wt = wt_root.clone();
                async move { Json(json!([{"directory": wt}])) }
            }),
        )
        .route("/api/worktree/refresh", post(|| async { Status::NO_CONTENT }));
    let opencode_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let opencode_addr = opencode_listener.local_addr().unwrap();
    let opencode_task = tokio::spawn(async move { axum::serve(opencode_listener, fake_opencode).await.unwrap() });

    let wid = Uuid::new_v4();
    let upstream_settings = settings::Settings::new(settings::document::Location::resolve(
        directory.join("upstream-config.yaml").to_str().unwrap(),
    ));
    let (tx, _) = tokio::sync::mpsc::channel(1);
    let upstream_app = Arc::new(App::new(
        test_auth(),
        0,
        directory.clone(),
        root.clone(),
        false,
        upstream_settings,
        json!({"serverId": "fake-ssh"}),
        opencode::Native::test_connection(opencode_addr),
        std::path::PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ));
    upstream_app.inner.lock().unwrap().workspaces.push(Workspace {
        id: wid,
        path: root.clone(),
        location: json!({"directory": root}),
        status: "running",
        name: None,
        request_id: None,
        temporary: None,
        proxy_path: format!("/workspaces/{wid}/instance"),
        binary_id: std::path::PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
    });
    let upstream_router = crate::git::routes()
        .route("/api/meta", get(|| async { Json(json!({"serverId": "fake-ssh", "capabilities": []})) }))
        .route("/api/auth/status", get(|| async { Json(json!({"authenticated": true})) }))
        .with_state(upstream_app);
    let upstream_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let upstream_addr = upstream_listener.local_addr().unwrap();
    let upstream_task = tokio::spawn(async move { axum::serve(upstream_listener, upstream_router).await.unwrap() });

    let host_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host_addr = host_listener.local_addr().unwrap();
    let (relay_app, expected) = build_relay_host(&directory, host_addr.port(), upstream_addr);
    let host_router = routes()
        .layer(axum::middleware::from_fn_with_state(relay_app.clone(), auth::admit))
        .with_state(relay_app.clone());
    let host_task = tokio::spawn(async move { axum::serve(host_listener, host_router).await.unwrap() });

    let client = Client::builder().no_proxy().timeout(Duration::from_secs(15)).build().unwrap();
    let (relay_base, relay_proof) = connect_saved_relay(&client, &format!("http://{host_addr}"), &expected).await;
    let status_tail = format!("/api/workspaces/{wid}/worktrees/root/git-status");

    let fetch = |url: String, proof_opt: Option<&str>| {
        let mut req = client.get(url);
        if let Some(p) = proof_opt {
            req = req.header(PROOF, p);
        }
        async move {
            let res = req.send().await.unwrap();
            assert_eq!(res.status(), Status::OK);
            let headers: HeaderMap = res.headers().clone();
            let body: Value = res.json().await.unwrap();
            (
                headers.get(TRUNCATED).and_then(|v| v.to_str().ok()).map(str::to_owned),
                headers.get(LIMIT).and_then(|v| v.to_str().ok()).map(str::to_owned),
                body,
            )
        }
    };

    // 1. Exact real limit (8 192 entries): direct and saved relay both report complete (no truncation headers).
    let direct_8192 = fetch(format!("http://{upstream_addr}{status_tail}"), None).await;
    let relay_8192 = fetch(format!("{relay_base}{status_tail}"), Some(&relay_proof)).await;
    assert_eq!(direct_8192.0, None);
    assert_eq!(direct_8192.1, None);
    assert_eq!(direct_8192.2.as_array().unwrap().len(), MAX_STATUS_ENTRIES);
    assert_eq!(relay_8192, direct_8192);

    // 2. Limit + 1 (8 193 entries): direct and saved relay both report truncated with identical headers and rows.
    let extra = format!("100644 {blob}\tf8192.txt\n");
    raw_git_stdin(&repo_dir, &["update-index", "--index-info"], Some(extra.as_bytes()));
    let direct_8193 = fetch(format!("http://{upstream_addr}{status_tail}"), None).await;
    let relay_8193 = fetch(format!("{relay_base}{status_tail}"), Some(&relay_proof)).await;
    assert_eq!(direct_8193.0.as_deref(), Some("1"));
    assert_eq!(direct_8193.1.as_deref(), Some("8192"));
    assert_eq!(direct_8193.2.as_array().unwrap().len(), MAX_STATUS_ENTRIES);
    assert!(
        direct_8193
            .2
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["stagedStatus"].is_string() || row["unstagedStatus"].is_string())
    );
    assert_eq!(relay_8193, direct_8193);

    assert!(relay_app.previews.close().await);
    host_task.abort();
    upstream_task.abort();
    opencode_task.abort();
    let _ = std::fs::remove_dir_all(directory);
}
