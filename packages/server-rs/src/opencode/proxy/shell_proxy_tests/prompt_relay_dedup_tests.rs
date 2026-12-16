//! Regression tests for P5 prompt-relay session-read deduplication and pre-env fence fallbacks.
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

use axum::{
    Json, Router,
    extract::{Request, State},
    http::{Method, StatusCode as Status},
    response::IntoResponse,
    routing::any,
};
use serde_json::json;
use tokio::sync::Semaphore;

use super::{Harness, enc, fake_native};
use crate::{
    opencode::proxy,
    worktrees::{
        fence,
        fence_test_trace::{BEFORE_ADMISSION, Pause},
    },
};

#[tokio::test]
async fn warm_rune_prompt_uses_two_session_reads_and_rechecks_on_pre_env_invalidation() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-relay-dedup").await;
    let path = "/api/session/ses_shell_owned/prompt";
    let query = format!("directory={}", enc(&h.root));
    let build_rune_req = || {
        let mut req =
            h.post_req(path, Some(&query), Some("application/json"), Some(br#"{"text":"hi"}"#.to_vec()), None);
        req.headers_mut().insert("x-codenomad-session-directory", enc(&h.root).parse().unwrap());
        req
    };

    // Warm up caches (exact_root_supported and disabled-memory cleanup).
    let res1 = proxy::relay(State(h.app.clone()), build_rune_req()).await.unwrap();
    assert_eq!(res1.status(), Status::OK);

    // 1. Warm Rune-style prompt with `?directory=` and `x-codenomad-session-directory` runs only
    //    2 GET /api/session/{id} (admission + dispatch) while still applying PUT /environment.
    h.clear_calls();
    h.native.session_reads.store(0, Relaxed);
    let res2 = proxy::relay(State(h.app.clone()), build_rune_req()).await.unwrap();
    assert_eq!(res2.status(), Status::OK);
    assert_eq!(h.native.session_reads.load(Relaxed), 2, "warm Rune prompt runs admission + dispatch only");
    let calls = h.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].path, "/api/session/ses_shell_owned/environment");
    assert_eq!(calls[1].path, path);

    // 2. Wrap native server so we can move `ses_shell_owned` to `foreign` while paused before
    //    fence admission and verify both invalidation paths force pre-env `recheck.verify()`.
    let moved = Arc::new(AtomicBool::new(false));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let router = Router::new().fallback(any({
        let native = h.native.clone();
        let moved = moved.clone();
        move |request: Request| {
            let (native, moved) = (native.clone(), moved.clone());
            async move {
                if request.method() == Method::GET && request.uri().path() == "/api/session/ses_shell_owned" {
                    native.session_reads.fetch_add(1, Relaxed);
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
                fake_native(State(native), request).await
            }
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    for use_fence_block in [false, true] {
        moved.store(false, Relaxed);
        h.clear_calls();
        h.native.session_reads.store(0, Relaxed);
        let pause = Arc::new(Pause { reached: Semaphore::new(0), release: Semaphore::new(0) });
        let req = h.post_req(path, None, Some("application/json"), Some(br#"{"text":"race"}"#.to_vec()), None);
        let app = h.app.clone();
        let pending = tokio::spawn(BEFORE_ADMISSION.scope(pause.clone(), proxy::relay(State(app), req)));
        tokio::time::timeout(Duration::from_secs(12), pause.reached.acquire()).await.unwrap().unwrap().forget();

        moved.store(true, Relaxed);
        if use_fence_block {
            let blocked = fence::block(&[fence::identity(&h.root)]).await.unwrap();
            drop(blocked);
        } else {
            h.app.note_session_placement_change(Some("ses_shell_owned"));
        }
        pause.release.add_permits(1);

        let response = pending.await.unwrap().unwrap();
        assert_eq!(response.status(), Status::FORBIDDEN, "use_fence_block={use_fence_block}");
        assert_eq!(
            response.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()),
            Some("1"),
            "use_fence_block={use_fence_block}"
        );
        assert!(
            h.calls().is_empty(),
            "invalidation before PUT /environment must refuse before environment or prompt (use_fence_block={use_fence_block})"
        );
        assert_eq!(
            h.native.session_reads.load(Relaxed),
            2,
            "invalidation must force pre-env recheck.verify() (use_fence_block={use_fence_block})"
        );
    }

    server.abort();
}
