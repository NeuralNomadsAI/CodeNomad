//! Prompt dispatch gate, scoped instruction directory, and linked-worktree inventory tests.
use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::{
    extract::State,
    http::{Method, StatusCode as Status, header},
    response::IntoResponse,
};
use serde_json::{Value, json};

use super::{Harness, enc};
use crate::opencode_proxy::{self as proxy, dispatch, prepare};

#[tokio::test]
async fn scoped_instructions_and_busy_follow_ups_use_the_same_owned_directory() {
    use base64::Engine;
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-owned-directory").await;
    std::fs::write(
        &h.app.settings.location.config,
        "server: {memoryEnabled: true, environmentVariables: {CNOMAD_FIXTURE_TEXT: '0123'}}\nui:\n  settings:\n    newConversationPermissions: autonomous\n    modelVisibility: {fixture: {hiddenModelIds: [first, second]}}\n    note: |-\n      One line\n      Another line\n",
    )
    .unwrap();
    for (session, directory) in [("ses_shell_sub", &h.root_sub), ("ses_shell_linked", &h.linked)] {
        h.clear_calls();
        let spelling = if cfg!(windows) {
            let dir = directory.to_str().unwrap();
            PathBuf::from(format!("{}{}", dir[..1].to_ascii_lowercase(), dir[1..].replace('\\', "/")))
        } else {
            PathBuf::from(format!("{}/", directory.display()))
        };
        let instruction =
            format!("/api/experimental/session/{session}/instructions/entries/codenomad.session-placement");
        let query = format!("directory={}", enc(&spelling));
        let bad_query = format!("directory={}", enc(&h.root));
        for (selector, bound) in [(&bad_query, &spelling), (&query, &h.root)] {
            let mut request = h.post_req(
                &instruction,
                Some(selector),
                Some("application/json"),
                Some(br#"{"value":"fixture"}"#.to_vec()),
                None,
            );
            *request.method_mut() = Method::PUT;
            request.headers_mut().insert("x-codenomad-session-directory", enc(bound).parse().unwrap());
            let response = proxy::relay(State(h.app.clone()), request).await.into_response();
            assert_eq!(response.status(), Status::FORBIDDEN);
        }
        let mut request = h.post_req(
            &instruction,
            Some(&query),
            Some("application/json"),
            Some(br#"{"value":"fixture"}"#.to_vec()),
            None,
        );
        *request.method_mut() = Method::PUT;
        request.headers_mut().insert("x-codenomad-session-directory", enc(&spelling).parse().unwrap());
        let response = proxy::relay(State(h.app.clone()), request).await.into_response();
        assert_eq!(response.status(), Status::NO_CONTENT);
        assert_eq!(h.calls().len(), 1);
        let mut upstream = reqwest::Url::parse("http://127.0.0.1/").unwrap();
        upstream.set_query(h.calls()[0].query.as_deref());
        assert_eq!(upstream.query_pairs().find(|(key, _)| key == "directory").unwrap().1, directory.to_str().unwrap());

        let path = format!("/api/session/{session}/prompt");
        let data = base64::engine::general_purpose::STANDARD.encode(vec![0u8; 354_952]);
        let text = "one\ntwo\nthree\nfour 🦀";
        for (delivery, image) in [("steer", false), ("steer", true), ("queue", false), ("queue", true)] {
            let mut payload = json!({"id":format!("msg_fixture_{delivery}_{image}"),"text":text,"delivery":delivery});
            if delivery == "queue" {
                payload["resume"] = json!(false);
            }
            if image {
                payload["files"] = json!([{"name":"clipboard.png","uri":format!("data:image/png;base64,{data}")}]);
            }
            h.clear_calls();
            let bytes = payload.to_string().into_bytes();
            let length = bytes.len();
            let mut request = h.post_req(&path, Some(&query), Some("application/json"), Some(bytes), None);
            request.headers_mut().insert(header::CONTENT_LENGTH, length.into());
            request.headers_mut().insert("x-codenomad-session-directory", enc(&spelling).parse().unwrap());
            let response = proxy::relay(State(h.app.clone()), request).await.into_response();
            assert_eq!(response.status(), Status::OK, "{delivery}");
            let calls = h.calls();
            assert_eq!(calls.len(), 2);
            assert!(calls[0].path.ends_with("/environment"));
            let env: Value = serde_json::from_slice(&calls[0].body).unwrap();
            assert_eq!(env["variables"]["CNOMAD_FIXTURE_TEXT"], "0123");
            assert_eq!(calls[1].path, path);
            assert_eq!(serde_json::from_slice::<Value>(&calls[1].body).unwrap(), payload);
        }
    }
}

#[tokio::test]
async fn dropping_the_response_after_receiving_a_prompt_does_not_replay_it() {
    use std::{
        io,
        sync::atomic::{AtomicUsize, Ordering::Relaxed},
    };

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-dispatch-connect-error").await;
    let path = "/api/session/ses_shell_owned/prompt";
    let request = h.post_req(path, None, Some("application/json"), Some(br#"{"text":"hello"}"#.to_vec()), None);
    let prepare::PreparedRelay::Dispatch(mut ctx) =
        Box::pin(prepare::prepare_relay(h.app.clone(), request, true)).await.unwrap()
    else {
        panic!("prompt preflight did not reach dispatch");
    };
    // Keep the preflight daemon live. This upstream consumes the entire POST and closes before
    // acknowledging it, including on any connection opened for a replay.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let posts = Arc::new(AtomicUsize::new(0));
    let counted = posts.clone();
    let server = tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let counted = counted.clone();
            let service = hyper::service::service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                let counted = counted.clone();
                async move {
                    assert_eq!(request.method(), Method::POST);
                    assert_eq!(request.uri().path(), path);
                    let body = axum::body::to_bytes(axum::body::Body::new(request.into_body()), 4096).await.unwrap();
                    assert_eq!(&body[..], br#"{"text":"hello"}"#);
                    counted.fetch_add(1, Relaxed);
                    Err::<axum::response::Response, _>(io::Error::other("drop prompt acknowledgement"))
                }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(hyper_util::rt::TokioIo::new(socket), service)
                .await;
        }
    });
    ctx.upstream = h.app.native.client.post(format!("http://{address}{path}")).body(r#"{"text":"hello"}"#);
    let response = Box::pin(dispatch::dispatch_upstream(*ctx)).await.into_response();
    assert_eq!(response.status(), Status::BAD_GATEWAY);
    assert!(!response.headers().contains_key("x-codenomad-before-dispatch"));
    assert_eq!(posts.load(Relaxed), 1);
    server.abort();
}

async fn permission_mode_server(h: &Harness) -> (String, tokio::task::JoinHandle<()>) {
    use axum::Extension;
    use tokio_util::sync::CancellationToken;

    let downstream = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!(
        "http://{}/api/workspaces/{}/sessions/ses_shell_owned/permission-mode",
        downstream.local_addr().unwrap(),
        h.ws_id
    );
    let relay = crate::sessions::routes(CancellationToken::new())
        .layer(Extension(crate::auth::Principal(CancellationToken::new())))
        .with_state(h.app.clone());
    (url, tokio::spawn(async move { axum::serve(downstream, relay).await.unwrap() }))
}

#[tokio::test]
async fn disconnect_cancels_permission_mode_put_before_patch() {
    use axum::{Router, extract::Request, routing::any};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    use tokio_util::sync::CancellationToken;

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("permission-mode-put-disconnect").await;
    let session = "ses_shell_owned";
    let locked_read = Arc::new(tokio::sync::Notify::new());
    let cancelled = CancellationToken::new();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let router = Router::new().fallback(any({
        let native = h.native.clone();
        let locked_read = locked_read.clone();
        let cancelled = cancelled.clone();
        let reads = Arc::new(AtomicUsize::new(0));
        move |request: Request| {
            let (native, locked_read, cancelled, reads) =
                (native.clone(), locked_read.clone(), cancelled.clone(), reads.clone());
            async move {
                if request.uri().path() == "/api/session/ses_shell_owned" {
                    assert_eq!(request.method(), Method::GET);
                    // Family lookup and two fresh checks precede the read under the rules lock.
                    if reads.fetch_add(1, Relaxed) == 3 {
                        let _cancel_on_drop = cancelled.drop_guard();
                        locked_read.notify_one();
                        return std::future::pending().await;
                    }
                }
                super::fake_native(State(native), request).await
            }
        }
    }));
    let native = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (url, server) = permission_mode_server(&h).await;
    let caller = tokio::spawn(h.app.native.client.put(url).json(&json!({"mode":"supervised"})).send());
    tokio::time::timeout(Duration::from_secs(15), locked_read.notified()).await.unwrap();
    caller.abort();
    tokio::time::timeout(Duration::from_secs(2), cancelled.cancelled()).await.unwrap();
    let input = json!({"permissions":[]});
    let lock = crate::sessions::permission_mode::lock_patch(session, &input);
    let _guard = tokio::time::timeout(Duration::from_secs(2), lock).await.unwrap().unwrap();
    server.abort();
    native.abort();
}

#[tokio::test]
async fn permission_mode_patch_and_readback_can_settle_after_preflight_expires() {
    use axum::{Json, Router, extract::Request, routing::any};
    use std::sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering::Relaxed},
    };
    use tokio::sync::{mpsc, oneshot};

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("permission-mode-put-late-settlement").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let (stage, mut stages) = mpsc::unbounded_channel();
    let permissions = Arc::new(Mutex::new(Value::Null));
    let router = Router::new().fallback(any({
        let native = h.native.clone();
        let reads = Arc::new(AtomicUsize::new(0));
        move |request: Request| {
            let (native, reads, stage, permissions) =
                (native.clone(), reads.clone(), stage.clone(), permissions.clone());
            async move {
                let path = request.uri().path();
                if path == "/api/config" {
                    return Json(json!([])).into_response();
                }
                if path != "/api/session/ses_shell_owned" {
                    return super::fake_native(State(native), request).await;
                }
                let method = request.method().clone();
                if method == Method::PATCH || reads.fetch_add(1, Relaxed) < 2 {
                    let (release, held) = oneshot::channel();
                    stage.send((method.clone(), release)).unwrap();
                    held.await.unwrap();
                }
                if method == Method::PATCH {
                    let body = axum::body::to_bytes(request.into_body(), 4096).await.unwrap();
                    *permissions.lock().unwrap() =
                        serde_json::from_slice::<Value>(&body).unwrap()["permissions"].clone();
                    return Status::NO_CONTENT.into_response();
                }
                Json(json!({"data": {
                    "id": "ses_shell_owned", "projectID": "project_shell_proxy", "location": {"directory": native.root},
                    "time": {"created": 1}, "permissions": *permissions.lock().unwrap()
                }}))
                .into_response()
            }
        }
    }));
    let native = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (url, server) = permission_mode_server(&h).await;
    let caller = tokio::spawn(h.app.native.client.put(url).json(&json!({"mode":"supervised"})).send());
    for expected in [Method::GET, Method::GET, Method::PATCH] {
        let (method, release) = tokio::time::timeout(Duration::from_secs(5), stages.recv()).await.unwrap().unwrap();
        assert_eq!(method, expected);
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(7)).await;
        tokio::time::resume();
        release.send(()).unwrap();
    }
    let response = tokio::time::timeout(Duration::from_secs(5), caller).await.unwrap().unwrap().unwrap();
    assert_eq!(response.status(), Status::OK);
    assert_eq!(response.json::<Value>().await.unwrap(), json!({"mode":"supervised"}));
    server.abort();
    native.abort();
}

#[tokio::test]
async fn permission_summary_gets_a_fresh_post_response_ownership_budget() {
    use crate::opencode::proof_read::ProofReadBudget;
    use axum::{Json, Router, routing::get};

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("permission-summary-post-response-proof").await;
    let path = "/api/session/ses_shell_owned/permission";
    let mut request = h.post_req(path, None, None, None, None);
    *request.method_mut() = Method::GET;
    request.headers_mut().insert("x-codenomad-permission-diff", "summary-v1".parse().unwrap());
    let prepare::PreparedRelay::Dispatch(mut ctx) =
        Box::pin(prepare::prepare_relay(h.app.clone(), request, false)).await.unwrap()
    else {
        panic!("permission summary did not reach dispatch");
    };
    ctx.proof_budget = ProofReadBudget::ending_at(tokio::time::Instant::now());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = Router::new().route(path, get(|| async { Json(json!({"data": []})) }));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    ctx.upstream = h.app.native.client.get(format!("http://{address}{path}"));
    let response = Box::pin(dispatch::dispatch_upstream(*ctx)).await.unwrap();
    assert_eq!(response.status(), Status::OK);
    server.abort();
}

#[tokio::test]
async fn transient_preflight_reads_retry_but_forwarded_prompts_do_not() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-native-error").await;
    let path = "/api/session/ses_shell_owned/prompt";
    for status in
        [Status::BAD_REQUEST, Status::from_u16(499).unwrap(), Status::BAD_GATEWAY, Status::SERVICE_UNAVAILABLE]
    {
        h.clear_calls();
        h.native.fail_next_session_read.store(true, std::sync::atomic::Ordering::Relaxed);
        *h.native.upstream_error.lock().unwrap() = Some((status, json!({"error":"opencode_unavailable_before_send"})));
        let response = proxy::relay(
            State(h.app.clone()),
            h.post_req(path, None, Some("application/json"), Some(br#"{"text":"hello"}"#.to_vec()), None),
        )
        .await
        .unwrap();
        assert_eq!(response.status(), status);
        assert!(!response.headers().contains_key("x-codenomad-before-dispatch"));
        assert_eq!(h.calls().iter().filter(|call| call.path == path).count(), 1);
    }
}

#[tokio::test]
async fn linked_prompt_uses_registrations_and_reports_inventory_outage_before_dispatch() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-registered-inventory").await;
    let query = format!("directory={}", enc(&h.linked));
    let relay = || {
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/session/ses_shell_linked/prompt",
                Some(&query),
                Some("application/json"),
                Some(br#"{"text":"hello"}"#.to_vec()),
                Some(&h.linked),
            ),
        )
    };
    let response = relay().await.unwrap();
    assert_eq!(response.status(), Status::OK);
    drop(response);
    assert_eq!(h.calls().len(), 2, "environment PUT followed by prompt POST");
    h.clear_calls();

    crate::worktrees::linked::invalidate(&h.app);
    *h.native.worktree_status.lock().unwrap() = Status::SERVICE_UNAVAILABLE;
    let response = relay().await.unwrap();
    assert_eq!(response.status(), Status::BAD_GATEWAY);
    assert_eq!(response.headers().get("x-codenomad-before-dispatch").unwrap(), "1");
    let body: Value = serde_json::from_slice(&axum::body::to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(body["error"], "opencode_unavailable_before_send");
    assert!(h.calls().is_empty(), "inventory failure must precede environment or prompt dispatch");
    assert_eq!(h.native.worktree_refreshes.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[tokio::test]
async fn prompt_targets_lose_authority_if_its_referenced_worktree_is_unregistered_while_sending() {
    use std::sync::atomic::Ordering::Relaxed;
    let _git = crate::git::test_git_serial().await;
    for selector in [false, true] {
        let h = Harness::new("prompt-worktree-revocation").await;
        let file = h.linked.join("attachment.txt");
        std::fs::write(&file, "fixture").unwrap();
        let mut input = json!({"text":"test"});
        if !selector {
            input["files"] = json!([{"uri": reqwest::Url::from_file_path(file).unwrap().as_str()}]);
        }
        let query = selector.then(|| format!("directory={}", enc(&h.linked)));
        let request = h.post_req(
            "/api/session/ses_shell_owned/prompt",
            query.as_deref(),
            Some("application/json"),
            Some(serde_json::to_vec(&input).unwrap()),
            None,
        );
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        *h.native.stall_route.lock().unwrap() =
            Some(("/api/session/ses_shell_owned/environment".into(), entered.clone(), release.clone()));
        let app = h.app.clone();
        let pending = tokio::spawn(async move { proxy::relay(State(app), request).await });
        tokio::time::timeout(Duration::from_secs(12), entered.notified()).await.unwrap();
        h.native.linked_registered.store(false, Relaxed);
        let workspace = h.app.workspace(&h.ws_id.to_string()).unwrap();
        crate::worktrees::linked::http_read(&h.app, &workspace, crate::worktrees::linked::ReadMode::Fresh)
            .await
            .unwrap();
        release.notify_one();
        let response = pending.await.unwrap().unwrap();
        assert_eq!(response.status(), Status::BAD_GATEWAY, "selector={selector}");
        assert_eq!(response.headers().get("x-codenomad-before-dispatch").unwrap(), "1");
        assert_eq!(h.calls().len(), 1, "only environment synchronization was dispatched");
    }
}

#[tokio::test]
async fn prompt_preflight_caches_environment_exact_root_and_eliminates_redundant_session_reads() {
    use crate::worktrees::fence_test_trace::{REQUEST, Trace};
    use std::sync::atomic::Ordering::Relaxed;

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-preflight-cache").await;
    let run_id = uuid::Uuid::new_v4();
    let cfg_first = format!("server: {{environmentVariables: {{CNOMAD_PREFLIGHT: 'first_{run_id}'}}}}\n");
    let cfg_secon = format!("server: {{environmentVariables: {{CNOMAD_PREFLIGHT: 'secon_{run_id}'}}}}\n");
    assert_eq!(cfg_first.len(), cfg_secon.len());
    std::fs::write(&h.app.settings.location.config, &cfg_first).unwrap();
    let trace = Trace::default();
    let send = |label: &'static str, path: &'static str, expected_cfg: String| {
        let h = &h;
        let trace = trace.clone();
        async move {
            h.clear_calls();
            h.native.session_reads.store(0, Relaxed);
            h.native.location_reads.store(0, Relaxed);
            h.native.memory_deletes.store(0, Relaxed);
            let parses_before = crate::opencode::session_environment::test_parse_count_for(expected_cfg.as_bytes());
            let req = h.post_req(path, None, Some("application/json"), Some(br#"{"text":"hi"}"#.to_vec()), None);
            let res = REQUEST.scope((label, trace.clone()), proxy::relay(State(h.app.clone()), req)).await.unwrap();
            assert_eq!(res.status(), Status::OK, "{label}");
            let parses =
                crate::opencode::session_environment::test_parse_count_for(expected_cfg.as_bytes()) - parses_before;
            let rev_parses = trace
                .lock()
                .unwrap()
                .iter()
                .filter(|line| line.as_str() == format!("{label} git command rev-parse"))
                .count();
            (
                h.calls(),
                h.native.session_reads.load(Relaxed),
                h.native.location_reads.load(Relaxed),
                h.native.memory_deletes.load(Relaxed),
                rev_parses,
                parses,
            )
        }
    };

    // 1. First prompt on ses_shell_owned (cold, memoryEnabled=false, autonomous): parses config.yaml once,
    //    runs PUT /environment, probes root once, runs one memory DELETE cleanup, skips the redundant
    //    pre-permission_mode recheck, and runs 4 session reads (admission + pre-env + memory::sync + dispatch).
    let (calls1, session_reads1, loc_reads1, mem_del1, rev_parses1, parses1) =
        send("prompt-1", "/api/session/ses_shell_owned/prompt", cfg_first.clone()).await;
    assert_eq!(calls1.len(), 2, "cold prompt must run PUT /environment then POST /prompt");
    assert_eq!(calls1[0].path, "/api/session/ses_shell_owned/environment");
    assert_eq!(
        serde_json::from_slice::<Value>(&calls1[0].body).unwrap()["variables"]["CNOMAD_PREFLIGHT"],
        format!("first_{run_id}")
    );
    assert_eq!(calls1[1].path, "/api/session/ses_shell_owned/prompt");
    assert_eq!(parses1, 1, "first prompt parses config.yaml once");
    assert_eq!(rev_parses1, 1, "cold exact_root_supported probes git rev-parse once");
    assert_eq!(loc_reads1, 1, "cold exact_root_supported queries /api/location once");
    assert_eq!(mem_del1, 1, "first disabled-memory prompt cleans codenomad.memory once");
    assert_eq!(session_reads1, 4, "cold prompt runs admission + pre-env + memory cleanup + dispatch");

    // 2. Second unchanged prompt on the same session: 0 config YAML re-parses, 0 git rev-parse,
    //    0 /api/location, 0 memory DELETE (already clean), still applies PUT /environment per send
    //    (SESSION_ENVIRONMENT.md), and keeps only 3 fenced session reads (admission + pre-env + dispatch).
    let (calls2, session_reads2, loc_reads2, mem_del2, rev_parses2, parses2) =
        send("prompt-2", "/api/session/ses_shell_owned/prompt", cfg_first.clone()).await;
    assert_eq!(calls2.len(), 2, "every send must still apply PUT /environment before POST /prompt");
    assert_eq!(calls2[0].path, "/api/session/ses_shell_owned/environment");
    assert_eq!(calls2[1].path, "/api/session/ses_shell_owned/prompt");
    assert_eq!(parses2, 0, "unchanged config.yaml bytes must hit SHA-256 parse cache");
    assert_eq!(rev_parses2, 0, "warm exact_root_supported must not spawn git rev-parse");
    assert_eq!(loc_reads2, 0, "warm exact_root_supported must not call /api/location");
    assert_eq!(mem_del2, 0, "already-clean session skips disabled-memory DELETE");
    assert_eq!(session_reads2, 3, "warm autonomous prompt runs admission + pre-env + dispatch only");

    // 2b. Warm /shell on the same session (no memory::sync, autonomous): 0 YAML re-parses, 0 rev-parse,
    //     0 /api/location, and 3 GET /api/session/{id} (admission + pre-env + dispatch).
    h.clear_calls();
    h.native.session_reads.store(0, Relaxed);
    h.native.location_reads.store(0, Relaxed);
    let shell_parses_before = crate::opencode::session_environment::test_parse_count_for(cfg_first.as_bytes());
    let shell_req = h.post_req(
        "/api/session/ses_shell_owned/shell",
        None,
        Some("application/json"),
        Some(br#"{"command":"pwd"}"#.to_vec()),
        None,
    );
    let shell_res =
        REQUEST.scope(("shell-2", trace.clone()), proxy::relay(State(h.app.clone()), shell_req)).await.unwrap();
    assert_eq!(shell_res.status(), Status::NO_CONTENT);
    assert_eq!(h.calls().len(), 2, "warm /shell still applies PUT /environment before POST /shell");
    assert_eq!(h.calls()[0].path, "/api/session/ses_shell_owned/environment");
    assert_eq!(h.calls()[1].path, "/api/session/ses_shell_owned/shell");
    assert_eq!(
        crate::opencode::session_environment::test_parse_count_for(cfg_first.as_bytes()) - shell_parses_before,
        0
    );
    assert_eq!(h.native.session_reads.load(Relaxed), 3, "warm autonomous /shell keeps 3 fenced session reads");
    assert_eq!(h.native.location_reads.load(Relaxed), 0);

    // 3. Modifying config.yaml (same length overwrite) immediately re-parses and applies new value.
    std::fs::write(&h.app.settings.location.config, &cfg_secon).unwrap();
    let (calls3, session_reads3, _, mem_del3, rev_parses3, parses3) =
        send("prompt-3", "/api/session/ses_shell_owned/prompt", cfg_secon.clone()).await;
    assert_eq!(calls3.len(), 2);
    assert_eq!(calls3[0].path, "/api/session/ses_shell_owned/environment");
    assert_eq!(
        serde_json::from_slice::<Value>(&calls3[0].body).unwrap()["variables"]["CNOMAD_PREFLIGHT"],
        format!("secon_{run_id}")
    );
    assert_eq!(parses3, 1);
    assert_eq!(rev_parses3, 0);
    assert_eq!(mem_del3, 0);
    assert_eq!(session_reads3, 3);

    // 4. Replacing the native endpoint immediately invalidates exact-root and memory-cleanup caches.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = h.native.clone();
    let server2 = tokio::spawn(async move {
        axum::serve(listener, axum::Router::new().fallback(axum::routing::any(super::fake_native)).with_state(state))
            .await
            .unwrap();
    });
    h.app.native.replace_test_endpoint(addr);
    let (calls4, session_reads4, loc_reads4, mem_del4, rev_parses4, parses4) =
        send("prompt-4", "/api/session/ses_shell_owned/prompt", cfg_secon.clone()).await;
    assert_eq!(calls4.len(), 2);
    assert_eq!(calls4[0].path, "/api/session/ses_shell_owned/environment");
    assert_eq!(parses4, 0);
    assert_eq!(rev_parses4, 1, "endpoint rotation must invalidate exact-root cache");
    assert_eq!(loc_reads4, 1, "endpoint rotation must re-verify /api/location");
    assert_eq!(mem_del4, 1, "endpoint rotation must re-clean codenomad.memory once");
    assert_eq!(session_reads4, 4);

    let (_, session_reads5, _, mem_del5, _, _) =
        send("prompt-5", "/api/session/ses_shell_owned/prompt", cfg_secon.clone()).await;
    assert_eq!(mem_del5, 0, "second prompt on rotated endpoint skips disabled-memory DELETE");
    assert_eq!(session_reads5, 3);
    server2.abort();
}

#[tokio::test]
async fn memory_disabled_short_circuit_retries_failed_cleanup_and_resumes_after_reenable() {
    use std::sync::atomic::Ordering::Relaxed;

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-memory-short-circuit").await;
    let path = "/api/session/ses_shell_owned/prompt";
    let send = || async {
        h.native.session_reads.store(0, Relaxed);
        h.native.memory_deletes.store(0, Relaxed);
        let req = h.post_req(path, None, Some("application/json"), Some(br#"{"text":"hi"}"#.to_vec()), None);
        let res = proxy::relay(State(h.app.clone()), req).await.unwrap();
        assert_eq!(res.status(), Status::OK);
        (h.native.session_reads.load(Relaxed), h.native.memory_deletes.load(Relaxed))
    };

    // 1. Failed DELETE must not mark the session clean; next prompt retries cleanup.
    h.native.fail_memory_delete.store(true, Relaxed);
    let (reads, deletes) = send().await;
    assert_eq!(deletes, 1, "first send attempts DELETE");
    assert_eq!(reads, 4);

    h.native.fail_memory_delete.store(false, Relaxed);
    let (reads, deletes) = send().await;
    assert_eq!(deletes, 1, "failed cleanup must be retried on next send");
    assert_eq!(reads, 4);

    // 2. Once cleaned, subsequent sends skip both DELETE and its ownership GET.
    let (reads, deletes) = send().await;
    assert_eq!(deletes, 0);
    assert_eq!(reads, 3);

    // 3. Once re-enabled, the titles are written once while they do not change, and disabling removes them again.
    std::fs::write(&h.app.settings.location.config, "server:\n  memoryEnabled: true\n").unwrap();
    let _ = send().await;
    let _ = send().await;
    assert_eq!(h.native.memory_puts.load(Relaxed), 1, "an unchanged memory entry makes no request");

    std::fs::write(&h.app.settings.location.config, "server:\n  memoryEnabled: false\n").unwrap();
    let (reads, deletes) = send().await;
    assert_eq!(deletes, 1, "transitioning true -> false must clean codenomad.memory again");
    assert_eq!(reads, 4);

    let (reads, deletes) = send().await;
    assert_eq!(deletes, 0, "subsequent disabled send skips DELETE again");
    assert_eq!(reads, 3);

    // 4. A direct proxied PUT to codenomad.memory invalidates that session's cleaned status.
    let instruction = "/api/experimental/session/ses_shell_owned/instructions/entries/codenomad.memory";
    let query = format!("directory={}", enc(&h.root));
    let mut put_req =
        h.post_req(instruction, Some(&query), Some("application/json"), Some(br#"{"value":"manual"}"#.to_vec()), None);
    *put_req.method_mut() = Method::PUT;
    put_req.headers_mut().insert("x-codenomad-session-directory", enc(&h.root).parse().unwrap());
    let put_res = proxy::relay(State(h.app.clone()), put_req).await.into_response();
    assert_eq!(put_res.status(), Status::NO_CONTENT);

    let (reads, deletes) = send().await;
    assert_eq!(deletes, 1, "direct PUT to codenomad.memory must re-arm cleanup");
    assert_eq!(reads, 4);

    let (reads, deletes) = send().await;
    assert_eq!(deletes, 0);
    assert_eq!(reads, 3);
}

#[tokio::test]
async fn permission_mode_skips_pre_refresh_recheck_when_autonomous_and_refreshes_on_out_of_band_transition() {
    use axum::{Json, Router, extract::Request, routing::any};
    use std::sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
    };

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-oob-supervised").await;
    let stored_permissions = Arc::new(Mutex::new(json!([])));
    let config_entries = Arc::new(Mutex::new(json!([])));
    let oob_transition = Arc::new(AtomicBool::new(false));
    let oob_reads = Arc::new(AtomicUsize::new(0));
    let oob_supervised_rules = Arc::new(Mutex::new(json!([])));
    let events = Arc::new(Mutex::new(Vec::<String>::new()));
    let patched_permissions = Arc::new(Mutex::new(Vec::<Value>::new()));

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let router = Router::new().fallback(any({
        let native = h.native.clone();
        let stored_permissions = stored_permissions.clone();
        let config_entries = config_entries.clone();
        let oob_transition = oob_transition.clone();
        let oob_reads = oob_reads.clone();
        let oob_supervised_rules = oob_supervised_rules.clone();
        let events = events.clone();
        let patched_permissions = patched_permissions.clone();
        move |request: Request| {
            let (
                native,
                stored_permissions,
                config_entries,
                oob_transition,
                oob_reads,
                oob_supervised_rules,
                events,
                patched_permissions,
            ) = (
                native.clone(),
                stored_permissions.clone(),
                config_entries.clone(),
                oob_transition.clone(),
                oob_reads.clone(),
                oob_supervised_rules.clone(),
                events.clone(),
                patched_permissions.clone(),
            );
            async move {
                let path = request.uri().path().to_owned();
                let method = request.method().clone();
                if path == "/api/config" && method == Method::GET {
                    return Json(config_entries.lock().unwrap().clone()).into_response();
                }
                if path == "/api/session/ses_shell_owned" && method == Method::PATCH {
                    let body = axum::body::to_bytes(request.into_body(), 8192).await.unwrap();
                    let perms = serde_json::from_slice::<Value>(&body).unwrap()["permissions"].clone();
                    *stored_permissions.lock().unwrap() = perms.clone();
                    if oob_transition.load(Relaxed) {
                        *oob_supervised_rules.lock().unwrap() = perms.clone();
                        patched_permissions.lock().unwrap().push(perms);
                        events.lock().unwrap().push("PATCH".into());
                    }
                    return Status::NO_CONTENT.into_response();
                }
                if path == "/api/session/ses_shell_owned" && method == Method::GET {
                    native.session_reads.fetch_add(1, Relaxed);
                    let perms = if oob_transition.load(Relaxed) {
                        let read_idx = oob_reads.fetch_add(1, Relaxed);
                        if read_idx < 2 { json!([]) } else { oob_supervised_rules.lock().unwrap().clone() }
                    } else {
                        stored_permissions.lock().unwrap().clone()
                    };
                    return Json(json!({"data": {
                        "id": "ses_shell_owned",
                        "projectID": "project_shell_proxy",
                        "location": {"directory": native.root},
                        "model": {"providerID": "openai", "id": "gpt-5"},
                        "title": "ses_shell_owned",
                        "time": {"created": 1, "busy": 2},
                        "permissions": perms
                    }}))
                    .into_response();
                }
                if path == "/api/session/ses_shell_owned/prompt"
                    && method == Method::POST
                    && oob_transition.load(Relaxed)
                {
                    events.lock().unwrap().push("POST /prompt".into());
                }
                super::fake_native(State(native), request).await
            }
        }
    }));
    let native_server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let (pm_url, pm_server) = permission_mode_server(&h).await;

    // 1. Arm real supervised ownership for ses_shell_owned via the permission-mode route.
    let pm_res = h.app.native.client.put(pm_url).json(&json!({"mode": "supervised"})).send().await.unwrap();
    assert_eq!(pm_res.status(), Status::OK);
    assert_eq!(pm_res.json::<Value>().await.unwrap(), json!({"mode": "supervised"}));
    *oob_supervised_rules.lock().unwrap() = stored_permissions.lock().unwrap().clone();

    // 2. While autonomous, warm prompt skips both memory cleanup and the redundant pre-permission_mode recheck.
    *stored_permissions.lock().unwrap() = json!([]);
    let prompt_path = "/api/session/ses_shell_owned/prompt";
    for (label, expected_reads) in [("cold-auto", 4usize), ("warm-auto", 3usize)] {
        h.native.session_reads.store(0, Relaxed);
        let req = h.post_req(prompt_path, None, Some("application/json"), Some(br#"{"text":"hi"}"#.to_vec()), None);
        let res = proxy::relay(State(h.app.clone()), req).await.unwrap();
        assert_eq!(res.status(), Status::OK, "{label}");
        assert_eq!(h.native.session_reads.load(Relaxed), expected_reads, "{label}");
    }

    // 3. Simulate an out-of-band switch to supervised between pre-env and dispatch with a new config deny rule.
    *config_entries.lock().unwrap() = json!([{
        "type": "document",
        "info": {"permissions": [{"action": "shell", "resource": "rm *", "effect": "deny"}]}
    }]);
    oob_reads.store(0, Relaxed);
    h.native.session_reads.store(0, Relaxed);
    oob_transition.store(true, Relaxed);

    let req = h.post_req(prompt_path, None, Some("application/json"), Some(br#"{"text":"hi"}"#.to_vec()), None);
    let res = proxy::relay(State(h.app.clone()), req).await.unwrap();
    assert_eq!(res.status(), Status::OK);
    assert_eq!(
        *events.lock().unwrap(),
        vec!["PATCH".to_owned(), "POST /prompt".to_owned()],
        "out-of-band supervised transition must refresh permissions before POST /prompt"
    );
    let patches = patched_permissions.lock().unwrap();
    assert_eq!(patches.len(), 1);
    let arr = patches[0].as_array().unwrap();
    assert!(
        arr.iter().any(|r| r == &json!({"action": "shell", "resource": "rm *", "effect": "deny"})),
        "refreshed supervised block must include projected deny rule: {arr:?}"
    );
    assert_eq!(
        oob_reads.load(Relaxed),
        7,
        "admission + pre-env + dispatch detect + refresh(read+replace-read+readback) + post-refresh recheck"
    );

    pm_server.abort();
    native_server.abort();
}

#[tokio::test]
async fn overlapped_environment_snapshot_preserves_admission_error_priority_and_fails_closed() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-env-overlap-priority").await;
    // Corrupt config.yaml so session_environment snapshot always fails closed.
    std::fs::write(&h.app.settings.location.config, "server: [unclosed\n").unwrap();

    // Missing session -> 404 takes precedence over corrupt config.yaml.
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req(
            "/api/session/ses_missing/prompt",
            None,
            Some("application/json"),
            Some(br#"{"text":"hi"}"#.to_vec()),
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::NOT_FOUND);
    assert_eq!(res.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));

    // Foreign session -> 403 SESSION_LOCATED_ELSEWHERE takes precedence over corrupt config.yaml.
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req(
            "/api/session/ses_shell_foreign/prompt",
            None,
            Some("application/json"),
            Some(br#"{"text":"hi"}"#.to_vec()),
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::FORBIDDEN);
    assert_eq!(res.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));
    let body: Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(body["reason"], crate::opencode::SESSION_LOCATED_ELSEWHERE);

    // Schedule carrier -> 403 takes precedence over corrupt config.yaml.
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req(
            "/api/session/ses_cn_schedule_1/prompt",
            None,
            Some("application/json"),
            Some(br#"{"text":"hi"}"#.to_vec()),
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::FORBIDDEN);
    assert_eq!(res.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));

    // Owned valid session -> fails closed with 502 session_environment_failed and dispatches nothing.
    h.clear_calls();
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req(
            "/api/session/ses_shell_owned/prompt",
            None,
            Some("application/json"),
            Some(br#"{"text":"hi"}"#.to_vec()),
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::BAD_GATEWAY);
    assert_eq!(res.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));
    let body: Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(body["error"], "session_environment_failed");
    assert!(h.calls().is_empty(), "corrupt config must refuse before PUT /environment or POST /prompt");
}

#[tokio::test]
async fn warm_subfolder_prompt_avoids_root_rev_parse_forwards_raw_json_and_fences_moves() {
    use crate::worktrees::fence_test_trace::{REQUEST, Trace};
    use axum::{Json, Router, extract::Request, routing::any};
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-subfolder-raw-move").await;
    let trace = Trace::default();
    let rev_parses = |label: &str| {
        trace.lock().unwrap().iter().filter(|line| line.as_str() == format!("{label} git command rev-parse")).count()
    };

    // 1. First prompt on subfolder session warms HTTP inventory; second warm prompt skips
    //    both `exact_root_supported` and `capture_directory_in -> root_only` `git rev-parse`.
    let raw_body = br#"{ "z_extra": 1,  "text": "raw-bytes" }"#;
    let sub_path = "/api/session/ses_shell_sub/prompt";
    let res1 = REQUEST
        .scope(
            ("sub-1", trace.clone()),
            proxy::relay(
                State(h.app.clone()),
                h.post_req(sub_path, None, Some("application/json"), Some(raw_body.to_vec()), None),
            ),
        )
        .await
        .unwrap();
    assert_eq!(res1.status(), Status::OK);

    h.clear_calls();
    h.native.location_reads.store(0, Relaxed);
    let res2 = REQUEST
        .scope(
            ("sub-2", trace.clone()),
            proxy::relay(
                State(h.app.clone()),
                h.post_req(sub_path, None, Some("application/json"), Some(raw_body.to_vec()), None),
            ),
        )
        .await
        .unwrap();
    assert_eq!(res2.status(), Status::OK);
    assert_eq!(rev_parses("sub-2"), 0, "warm subfolder prompt must not spawn git rev-parse");
    assert_eq!(h.native.location_reads.load(Relaxed), 0, "warm subfolder prompt must not call /api/location");
    let calls = h.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].path, "/api/session/ses_shell_sub/environment");
    assert_eq!(calls[1].path, sub_path);
    assert_eq!(calls[1].content_type.as_deref(), Some("application/json"));
    assert_eq!(
        calls[1].body.as_slice(),
        raw_body.as_slice(),
        "unchanged prompt body forwards validated raw JSON bytes"
    );

    // 2. Prompt with a `location.directory` alias still translates and re-serializes the body.
    h.clear_calls();
    let alias = if cfg!(windows) {
        let dir = h.root_sub.to_str().unwrap();
        format!("{}{}", dir[..1].to_ascii_lowercase(), dir[1..].replace('\\', "/"))
    } else {
        format!("{}/", h.root_sub.display())
    };
    let aliased_body = serde_json::to_vec(&json!({"text": "aliased", "location": {"directory": alias}})).unwrap();
    let res3 = proxy::relay(
        State(h.app.clone()),
        h.post_req(sub_path, None, Some("application/json"), Some(aliased_body), None),
    )
    .await
    .unwrap();
    assert_eq!(res3.status(), Status::OK);
    let forwarded: Value = serde_json::from_slice(&h.calls()[1].body).unwrap();
    assert_eq!(forwarded["location"]["directory"], h.root_sub.to_str().unwrap());

    // 3. A concurrent move to a foreign directory while PUT /environment is in flight is refused
    //    before POST /prompt with `x-codenomad-before-dispatch: 1` and zero prompt dispatches.
    let moved = Arc::new(AtomicBool::new(false));
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let router = Router::new().fallback(any({
        let native = h.native.clone();
        let moved = moved.clone();
        let entered = entered.clone();
        let release = release.clone();
        move |request: Request| {
            let (native, moved, entered, release) = (native.clone(), moved.clone(), entered.clone(), release.clone());
            async move {
                let path = request.uri().path().to_owned();
                if request.method() == Method::GET && path == "/api/session/ses_shell_owned" {
                    let dir = if moved.load(Relaxed) { &native.foreign } else { &native.root };
                    return Json(json!({"data": {
                        "id": "ses_shell_owned",
                        "projectID": "project_shell_proxy",
                        "location": {"directory": dir},
                        "model": {"providerID": "openai", "id": "gpt-5"},
                        "title": "ses_shell_owned",
                        "time": {"created": 1, "busy": 2}
                    }}))
                    .into_response();
                }
                if request.method() == Method::PUT && path == "/api/session/ses_shell_owned/environment" {
                    entered.notify_one();
                    release.notified().await;
                }
                super::fake_native(State(native), request).await
            }
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    h.clear_calls();
    let app = h.app.clone();
    let req = h.post_req(
        "/api/session/ses_shell_owned/prompt",
        None,
        Some("application/json"),
        Some(br#"{"text":"move-race"}"#.to_vec()),
        None,
    );
    let pending = tokio::spawn(async move { proxy::relay(State(app), req).await });
    tokio::time::timeout(Duration::from_secs(12), entered.notified()).await.unwrap();
    moved.store(true, Relaxed);
    release.notify_one();
    let response = pending.await.unwrap().unwrap();
    assert_eq!(response.status(), Status::FORBIDDEN);
    assert_eq!(response.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()), Some("1"));
    assert_eq!(h.calls().len(), 1, "only PUT /environment ran; POST /prompt must never dispatch");
    assert_eq!(h.calls()[0].path, "/api/session/ses_shell_owned/environment");
    server.abort();
}
