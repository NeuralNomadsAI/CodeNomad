//! Prompt dispatch gate, scoped instruction directory, and linked-worktree inventory tests.
use std::{path::PathBuf, sync::Arc, time::Duration};

use axum::{
    extract::State,
    http::{Method, StatusCode as Status, header},
    response::IntoResponse,
};
use serde_json::{Value, json};

use super::{Harness, enc};
use crate::opencode::proxy::{self, dispatch, prepare};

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
        for (idx, (delivery, image)) in
            [("steer", false), ("steer", true), ("queue", false), ("queue", true)].into_iter().enumerate()
        {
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
            if idx == 0 {
                assert_eq!(calls.len(), 2);
                assert!(calls[0].path.ends_with("/environment"));
                let env: Value = serde_json::from_slice(&calls[0].body).unwrap();
                assert_eq!(env["variables"]["CNOMAD_FIXTURE_TEXT"], "0123");
                assert_eq!(calls[1].path, path);
                assert_eq!(serde_json::from_slice::<Value>(&calls[1].body).unwrap(), payload);
            } else {
                assert_eq!(calls.len(), 1, "unchanged follow-up prompt must skip redundant PUT /environment");
                assert_eq!(calls[0].path, path);
                assert_eq!(serde_json::from_slice::<Value>(&calls[0].body).unwrap(), payload);
            }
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
    std::fs::write(&h.app.settings.location.config, "server: {environmentVariables: {CNOMAD_PREFLIGHT: first}}\n")
        .unwrap();
    let trace = Trace::default();
    let send = |label: &'static str, path: &'static str| {
        let h = &h;
        let trace = trace.clone();
        async move {
            h.clear_calls();
            h.native.session_reads.store(0, Relaxed);
            h.native.location_reads.store(0, Relaxed);
            let parses_before = crate::opencode::session_environment::test_parse_count();
            let req = h.post_req(path, None, Some("application/json"), Some(br#"{"text":"hi"}"#.to_vec()), None);
            let res = REQUEST.scope((label, trace.clone()), proxy::relay(State(h.app.clone()), req)).await.unwrap();
            assert_eq!(res.status(), Status::OK, "{label}");
            let parses = crate::opencode::session_environment::test_parse_count() - parses_before;
            let rev_parses = trace
                .lock()
                .unwrap()
                .iter()
                .filter(|line| line.as_str() == format!("{label} git command rev-parse"))
                .count();
            (h.calls(), h.native.session_reads.load(Relaxed), h.native.location_reads.load(Relaxed), rev_parses, parses)
        }
    };

    // 1. First prompt on ses_shell_owned (cold): parses config.yaml once, runs PUT /environment,
    //    probes root once, and reads session 3 times (admission + pre-env fence + final dispatch fence).
    let (calls1, session_reads1, loc_reads1, rev_parses1, parses1) =
        send("prompt-1", "/api/session/ses_shell_owned/prompt").await;
    assert_eq!(calls1.len(), 2, "cold prompt must run PUT /environment then POST /prompt");
    assert_eq!(calls1[0].path, "/api/session/ses_shell_owned/environment");
    assert_eq!(serde_json::from_slice::<Value>(&calls1[0].body).unwrap()["variables"]["CNOMAD_PREFLIGHT"], "first");
    assert_eq!(calls1[1].path, "/api/session/ses_shell_owned/prompt");
    assert_eq!(parses1, 1, "first prompt parses config.yaml once");
    assert_eq!(rev_parses1, 1, "cold exact_root_supported probes git rev-parse once");
    assert_eq!(loc_reads1, 1, "cold exact_root_supported queries /api/location once");
    assert_eq!(session_reads1, 3, "cold prompt reads session at admission, pre-env fence, and dispatch fence");

    // 2. Second unchanged prompt on the same session: 0 config re-parses, 0 PUT /environment,
    //    0 git rev-parse, 0 /api/location, and only 3 GET /api/session/{id} (admission + pre-memory fence
    //    + final dispatch fence, down from 7); warm /shell needs only 2 GET /api/session/{id} (admission + dispatch).
    let (calls2, session_reads2, loc_reads2, rev_parses2, parses2) =
        send("prompt-2", "/api/session/ses_shell_owned/prompt").await;
    assert_eq!(calls2.len(), 1, "unchanged 2nd prompt must skip redundant PUT /environment");
    assert_eq!(calls2[0].path, "/api/session/ses_shell_owned/prompt");
    assert_eq!(parses2, 0, "unchanged config.yaml must not re-parse");
    assert_eq!(rev_parses2, 0, "warm exact_root_supported must not spawn git rev-parse");
    assert_eq!(loc_reads2, 0, "warm exact_root_supported must not call /api/location");
    assert_eq!(session_reads2, 3, "warm prompt must keep only admission, pre-memory, and final dispatch session reads");

    // 2b. Warm /shell on the same session (no memory::sync): 0 PUT /environment, 0 rev-parse,
    //     0 /api/location, and only 2 GET /api/session/{id} (admission + final dispatch fence).
    h.clear_calls();
    h.native.session_reads.store(0, Relaxed);
    h.native.location_reads.store(0, Relaxed);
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
    assert_eq!(h.calls().len(), 1, "warm /shell must skip redundant PUT /environment");
    assert_eq!(h.calls()[0].path, "/api/session/ses_shell_owned/shell");
    assert_eq!(h.native.session_reads.load(Relaxed), 2, "warm /shell keeps only admission + dispatch session reads");
    assert_eq!(h.native.location_reads.load(Relaxed), 0);

    // 3. Modifying config.yaml (same length overwrite) immediately re-parses and re-PUTs /environment.
    std::fs::write(&h.app.settings.location.config, "server: {environmentVariables: {CNOMAD_PREFLIGHT: secon}}\n")
        .unwrap();
    let (calls3, _, _, rev_parses3, parses3) = send("prompt-3", "/api/session/ses_shell_owned/prompt").await;
    assert_eq!(calls3.len(), 2, "config.yaml edit must immediately trigger PUT /environment");
    assert_eq!(calls3[0].path, "/api/session/ses_shell_owned/environment");
    assert_eq!(serde_json::from_slice::<Value>(&calls3[0].body).unwrap()["variables"]["CNOMAD_PREFLIGHT"], "secon");
    assert_eq!(parses3, 1);
    assert_eq!(rev_parses3, 0);

    // 4. Moving the same session to another worktree immediately triggers PUT /environment.
    *h.native.override_owned_dir.lock().unwrap() = Some(h.linked.clone());
    let (calls4, _, _, _, parses4) = send("prompt-4", "/api/session/ses_shell_owned/prompt").await;
    assert_eq!(calls4.len(), 2, "worktree move must immediately re-apply PUT /environment");
    assert_eq!(calls4[0].path, "/api/session/ses_shell_owned/environment");
    assert_eq!(parses4, 0, "config.yaml itself did not change");
    *h.native.override_owned_dir.lock().unwrap() = None;

    // 5. Different session immediately triggers PUT /environment without re-parsing config.yaml.
    let (calls5, _, _, _, parses5) = send("prompt-5", "/api/session/ses_shell_sub/prompt").await;
    assert_eq!(calls5.len(), 2, "new session must apply PUT /environment");
    assert_eq!(calls5[0].path, "/api/session/ses_shell_sub/environment");
    assert_eq!(parses5, 0);

    // 6. Replacing the native endpoint immediately invalidates both applied-env and exact-root caches.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let state = h.native.clone();
    let server2 = tokio::spawn(async move {
        axum::serve(listener, axum::Router::new().fallback(axum::routing::any(super::fake_native)).with_state(state))
            .await
            .unwrap();
    });
    h.app.native.replace_test_endpoint(addr);
    let (calls6, _, loc_reads6, rev_parses6, parses6) = send("prompt-6", "/api/session/ses_shell_owned/prompt").await;
    assert_eq!(calls6.len(), 2, "endpoint rotation must re-apply PUT /environment");
    assert_eq!(calls6[0].path, "/api/session/ses_shell_owned/environment");
    assert_eq!(parses6, 0);
    assert_eq!(rev_parses6, 1, "endpoint rotation must invalidate exact-root cache");
    assert_eq!(loc_reads6, 1, "endpoint rotation must re-verify /api/location");
    server2.abort();
}
