//! Regression tests for P5 prompt-relay FS deduplication/offloading and unconditional pre-env rechecks.
use std::{
    path::PathBuf,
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
    opencode_proxy as proxy,
    worktrees::fence_test_trace::{BEFORE_ADMISSION, Pause},
};

#[tokio::test]
async fn warm_rune_prompt_keeps_three_authoritative_reads_and_blocks_oob_pre_env_mutations() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("prompt-relay-dedup").await;
    let path = "/api/session/ses_shell_owned/prompt";
    let query = format!("directory={}", enc(&h.root));
    let alias = if cfg!(windows) {
        let dir = h.root.to_str().unwrap();
        PathBuf::from(format!("{}{}", dir[..1].to_ascii_lowercase(), dir[1..].replace('\\', "/")))
    } else {
        PathBuf::from(format!("{}/", h.root.display()))
    };
    let build_rune_req = |bound: &PathBuf| {
        let mut req =
            h.post_req(path, Some(&query), Some("application/json"), Some(br#"{"text":"hi"}"#.to_vec()), None);
        req.headers_mut().insert("x-codenomad-session-directory", enc(bound).parse().unwrap());
        req
    };

    // Warm up caches (exact_root_supported and disabled-memory cleanup).
    let res1 = proxy::relay(State(h.app.clone()), build_rune_req(&h.root)).await.unwrap();
    assert_eq!(res1.status(), Status::OK);

    // 1. Warm Rune-style prompts (both exact and aliased bound header spellings) preserve all 3
    //    authoritative GET /api/session/{id} reads (admission + pre-env + dispatch) plus PUT /environment.
    for (label, bound) in [("exact", &h.root), ("alias", &alias)] {
        h.clear_calls();
        h.native.session_reads.store(0, Relaxed);
        let res = proxy::relay(State(h.app.clone()), build_rune_req(bound)).await.unwrap();
        assert_eq!(res.status(), Status::OK, "{label}");
        assert_eq!(
            h.native.session_reads.load(Relaxed),
            3,
            "warm Rune prompt ({label}) keeps admission + pre-env + dispatch reads"
        );
        let calls = h.calls();
        assert_eq!(calls.len(), 2, "{label}");
        assert_eq!(calls[0].path, "/api/session/ses_shell_owned/environment");
        assert_eq!(calls[1].path, path);
    }

    // 2. Wrap native server so we can mutate `ses_shell_owned` out-of-band (without any local
    //    placement notification or fence::block) between admission and pre-env `recheck.verify()`.
    let moved = Arc::new(AtomicBool::new(false));
    let carrier = Arc::new(AtomicBool::new(false));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let router = Router::new().fallback(any({
        let native = h.native.clone();
        let moved = moved.clone();
        let carrier = carrier.clone();
        move |request: Request| {
            let (native, moved, carrier) = (native.clone(), moved.clone(), carrier.clone());
            async move {
                if request.method() == Method::GET && request.uri().path() == "/api/session/ses_shell_owned" {
                    native.session_reads.fetch_add(1, Relaxed);
                    let dir = if moved.load(Relaxed) { &native.foreign } else { &native.root };
                    let mut data = json!({
                        "id": "ses_shell_owned",
                        "projectID": "project_shell_proxy",
                        "location": {"directory": dir},
                        "model": {"providerID": "openai", "id": "gpt-5"},
                        "title": "ses_shell_owned",
                        "time": {"created": 1, "busy": 2}
                    });
                    if carrier.load(Relaxed) {
                        data["metadata"] = json!({"codenomad.schedule-carrier": true});
                    }
                    return Json(json!({"data": data})).into_response();
                }
                fake_native(State(native), request).await
            }
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    for (label, flip_move, flip_carrier) in [("oob-move", true, false), ("oob-carrier", false, true)] {
        moved.store(false, Relaxed);
        carrier.store(false, Relaxed);
        h.clear_calls();
        h.native.session_reads.store(0, Relaxed);
        let pause = Arc::new(Pause { reached: Semaphore::new(0), release: Semaphore::new(0) });
        let req = h.post_req(path, None, Some("application/json"), Some(br#"{"text":"race"}"#.to_vec()), None);
        let app = h.app.clone();
        let pending = tokio::spawn(BEFORE_ADMISSION.scope(pause.clone(), proxy::relay(State(app), req)));
        tokio::time::timeout(Duration::from_secs(12), pause.reached.acquire()).await.unwrap().unwrap().forget();

        moved.store(flip_move, Relaxed);
        carrier.store(flip_carrier, Relaxed);
        pause.release.add_permits(1);

        let response = pending.await.unwrap().unwrap();
        assert_eq!(response.status(), Status::FORBIDDEN, "{label}");
        assert_eq!(
            response.headers().get("x-codenomad-before-dispatch").and_then(|v| v.to_str().ok()),
            Some("1"),
            "{label}"
        );
        assert!(
            h.calls().is_empty(),
            "out-of-band {label} before PUT /environment must refuse before environment or prompt"
        );
        assert_eq!(
            h.native.session_reads.load(Relaxed),
            2,
            "admission + unconditional pre-env recheck.verify() must catch {label}"
        );
    }

    server.abort();
}
