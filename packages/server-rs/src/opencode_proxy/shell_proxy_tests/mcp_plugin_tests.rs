//! MCP connect/disconnect and plugin check/update proxy contract tests.
use axum::{extract::State, http::StatusCode as Status};
use serde_json::{Value, json};

use super::{Harness, enc};
use crate::{opencode_proxy as proxy, worktrees::fence};

#[tokio::test]
async fn mcp_toggles_and_plugin_actions_enforce_ownership_validation_and_fences() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("mcp-plugin-proxy").await;

    // 1. MCP connect & disconnect: empty body without Content-Type (codenomad-client shape) on linked worktree & subfolder.
    let linked_q = format!("location[directory]={}", enc(&h.linked));
    let sub_q = format!("location[directory]={}", enc(&h.root_sub));
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req("/api/experimental/mcp/my-server/connect", Some(&linked_q), None, None, None),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::OK);

    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req("/api/experimental/mcp/my-server/disconnect", Some(&sub_q), None, None, None),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::OK);

    // Default location (no query/body/header) resolves to workspace root and omits empty JSON body.
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req("/api/experimental/mcp/my-server/connect", None, None, None, None),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::OK);

    // 2. Plugin check & update: query, body location (stripped & promoted to query), and x-codenomad-location header.
    let check_body = serde_json::to_vec(&json!({"target": "fixture@latest"})).unwrap();
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req("/api/plugin/check", Some(&linked_q), Some("application/json"), Some(check_body), None),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::OK);

    let update_with_body_loc =
        serde_json::to_vec(&json!({"targets": ["fixture@latest"], "location": {"directory": h.linked}})).unwrap();
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req("/api/plugin/update", None, Some("application/json"), Some(update_with_body_loc), None),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::OK);

    // Ambient header x-codenomad-location translates to x-opencode-directory.
    let check_hdr_body = serde_json::to_vec(&json!({"target": "hdr@1.0.0"})).unwrap();
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req("/api/plugin/check", None, Some("application/json"), Some(check_hdr_body), Some(&h.linked)),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::OK);

    let calls = h.calls();
    assert_eq!(calls.len(), 6);
    assert_eq!(calls[0].path, "/api/experimental/mcp/my-server/connect");
    assert!(calls[0].body.is_empty());
    assert!(calls[0].content_type.is_none());
    assert!(
        calls[0]
            .query
            .as_deref()
            .is_some_and(|q| q.contains("location%5Bdirectory%5D=") || q.contains("location[directory]="))
    );
    assert_eq!(calls[4].path, "/api/plugin/update");
    assert_eq!(calls[4].content_type.as_deref(), Some("application/json"));
    assert_eq!(serde_json::from_slice::<Value>(&calls[4].body).unwrap(), json!({"targets": ["fixture@latest"]}));
    let promoted: Vec<(String, String)> =
        reqwest::Url::parse(&format!("http://localhost/?{}", calls[4].query.as_deref().unwrap_or("")))
            .unwrap()
            .query_pairs()
            .into_owned()
            .collect();
    assert_eq!(
        promoted,
        vec![("location[directory]".to_owned(), h.linked.to_string_lossy().into_owned())],
        "body location must promote exact linked directory to query"
    );
    assert_eq!(calls[5].path, "/api/plugin/check");
    assert!(calls[5].dir_header.is_some(), "x-codenomad-location must forward x-opencode-directory");

    // 3. Upstream error passes through untouched (not rewritten as account contract error).
    h.clear_calls();
    *h.native.upstream_error.lock().unwrap() =
        Some((Status::UNPROCESSABLE_ENTITY, json!({"error": "plugin_check_failed"})));
    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req(
            "/api/plugin/check",
            None,
            Some("application/json"),
            Some(serde_json::to_vec(&json!({"target": "bad@1"})).unwrap()),
            None,
        ),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::UNPROCESSABLE_ENTITY);
    let err_body: Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(err_body, json!({"error": "plugin_check_failed"}));
    *h.native.upstream_error.lock().unwrap() = None;

    // 4. Refusals: foreign query/body/top-level directory/header, workspaceID, conflicting locations, invalid bodies, carrier metadata.
    h.clear_calls();
    let foreign_q = format!("location[directory]={}", enc(&h.foreign));
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req("/api/experimental/mcp/my-server/connect", Some(&foreign_q), None, None, None),
        )
        .await
        .unwrap_err()
        .0,
        Status::FORBIDDEN
    );
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req("/api/plugin/check", Some(&foreign_q), Some("application/json"), Some(b"{}".to_vec()), None),
        )
        .await
        .unwrap_err()
        .0,
        Status::FORBIDDEN
    );
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/plugin/update",
                None,
                Some("application/json"),
                Some(serde_json::to_vec(&json!({"targets":["x"],"location":{"directory": h.foreign}})).unwrap()),
                None,
            ),
        )
        .await
        .unwrap_err()
        .0,
        Status::FORBIDDEN
    );
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/plugin/check",
                None,
                Some("application/json"),
                Some(serde_json::to_vec(&json!({"directory": h.foreign})).unwrap()),
                None,
            ),
        )
        .await
        .unwrap_err()
        .0,
        Status::FORBIDDEN
    );
    // Conflicting query vs header -> 400
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req("/api/experimental/mcp/my-server/connect", Some(&linked_q), None, None, Some(&h.root)),
        )
        .await
        .unwrap_err()
        .0,
        Status::BAD_REQUEST
    );
    // Unknown body key / invalid target / schedule carrier metadata
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/experimental/mcp/my-server/connect",
                None,
                Some("application/json"),
                Some(b"{\"extra\":true}".to_vec()),
                None,
            ),
        )
        .await
        .unwrap_err()
        .0,
        Status::BAD_REQUEST
    );
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/plugin/check",
                None,
                Some("application/json"),
                Some(serde_json::to_vec(&json!({"target": "   "})).unwrap()),
                None,
            ),
        )
        .await
        .unwrap_err()
        .0,
        Status::BAD_REQUEST
    );
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/plugin/update",
                None,
                Some("application/json"),
                Some(serde_json::to_vec(&json!({"targets": [123]})).unwrap()),
                None,
            ),
        )
        .await
        .unwrap_err()
        .0,
        Status::BAD_REQUEST
    );
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req(
                "/api/plugin/check",
                None,
                Some("application/json"),
                Some(serde_json::to_vec(&json!({"metadata":{"schedule":true}})).unwrap()),
                None,
            ),
        )
        .await
        .unwrap_err()
        .0,
        Status::FORBIDDEN
    );
    // Worktree deletion fence blocks MCP and plugin mutations with 409.
    let key = fence::identity(&h.linked);
    let _block = fence::try_block(std::slice::from_ref(&key)).unwrap();
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req("/api/experimental/mcp/my-server/connect", Some(&linked_q), None, None, None),
        )
        .await
        .unwrap_err()
        .0,
        Status::CONFLICT
    );
    assert_eq!(
        proxy::relay(
            State(h.app.clone()),
            h.post_req("/api/plugin/check", Some(&linked_q), Some("application/json"), Some(b"{}".to_vec()), None),
        )
        .await
        .unwrap_err()
        .0,
        Status::CONFLICT
    );
    drop(_block);

    assert!(h.calls().is_empty(), "none of the refused MCP and plugin requests may reach native upstream");
}

#[tokio::test]
async fn mcp_slash_named_servers_preserve_encoded_segment_and_reject_traversal() {
    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("mcp-slash-proxy").await;
    let linked_q = format!("location[directory]={}", enc(&h.linked));

    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req("/api/experimental/mcp/org%2Flinear/connect", Some(&linked_q), None, None, None),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::OK);

    let res = proxy::relay(
        State(h.app.clone()),
        h.post_req("/api/experimental/mcp/%40scope%2Fdocs%2Fv2/disconnect", Some(&linked_q), None, None, None),
    )
    .await
    .unwrap();
    assert_eq!(res.status(), Status::OK);

    let calls = h.calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].path, "/api/experimental/mcp/org%2Flinear/connect");
    assert_eq!(calls[1].path, "/api/experimental/mcp/@scope%2Fdocs%2Fv2/disconnect");

    h.clear_calls();
    for (bad_path, expected_status) in [
        ("/api/experimental/mcp/org/linear/connect", Status::FORBIDDEN),
        ("/api/experimental/mcp/org%252Flinear/connect", Status::BAD_REQUEST),
        ("/api/experimental/mcp/org%2F..%2Fadmin/connect", Status::BAD_REQUEST),
        ("/api/experimental/mcp/org%5Clinear/connect", Status::BAD_REQUEST),
        ("/api/experimental/mcp/org%00linear/connect", Status::BAD_REQUEST),
    ] {
        let err = proxy::relay(State(h.app.clone()), h.post_req(bad_path, Some(&linked_q), None, None, None))
            .await
            .unwrap_err();
        assert_eq!(err.0, expected_status, "path={bad_path}");
    }
    assert!(h.calls().is_empty(), "rejected MCP slash/traversal paths must never reach upstream");

    // Single-integration GET for MCP OAuth discovery passes for owned locations and refuses foreign ones.
    let res =
        proxy::relay(State(h.app.clone()), h.get_req("/api/integration/mcp_deadbeef12345678", Some(&linked_q), None))
            .await
            .unwrap();
    assert_eq!(res.status(), Status::OK);
    let foreign_q = format!("location[directory]={}", enc(&h.foreign));
    assert_eq!(
        proxy::relay(State(h.app.clone()), h.get_req("/api/integration/mcp_deadbeef12345678", Some(&foreign_q), None),)
            .await
            .unwrap_err()
            .0,
        Status::FORBIDDEN
    );
}

#[tokio::test]
async fn catalog_proxy_forwards_if_none_match_etag_vary_and_304_without_invalidating_endpoint() {
    use axum::{
        Router,
        body::Body,
        extract::Request,
        http::{HeaderValue, Method, header},
        response::Response,
        routing::any,
    };

    let _git = crate::git::test_git_serial().await;
    let h = Harness::new("catalog-etag-304").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    h.app.native.replace_test_endpoint(listener.local_addr().unwrap());
    let endpoint = h.app.native.endpoint().unwrap();

    let router = Router::new().fallback(any({
        let native = h.native.clone();
        move |request: Request| {
            let native = native.clone();
            async move {
                if request.method() == Method::GET && request.uri().path() == "/api/model" {
                    let matched = request.headers().get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok())
                        == Some(r#"W/"model-v1""#);
                    if matched {
                        return Response::builder()
                            .status(Status::NOT_MODIFIED)
                            .header(header::ETAG, r#"W/"model-v1""#)
                            .header(header::CACHE_CONTROL, "no-cache")
                            .header(header::VARY, "Accept-Encoding")
                            .header(header::VARY, "x-opencode-directory")
                            .body(Body::empty())
                            .unwrap();
                    }
                    return Response::builder()
                        .status(Status::OK)
                        .header(header::CONTENT_TYPE, "application/json")
                        .header(header::ETAG, r#"W/"model-v1""#)
                        .header(header::VARY, "Accept-Encoding")
                        .header(header::VARY, "x-opencode-directory")
                        .body(Body::from(r#"{"data":[{"id":"m1"}]}"#))
                        .unwrap();
                }
                super::fake_native(State(native), request).await
            }
        }
    }));
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let first = proxy::relay(State(h.app.clone()), h.get_req("/api/model", None, None)).await.unwrap();
    assert_eq!(first.status(), Status::OK);
    assert_eq!(first.headers().get(header::ETAG).and_then(|v| v.to_str().ok()), Some(r#"W/"model-v1""#));
    assert_eq!(
        first.headers().get(header::VARY).and_then(|v| v.to_str().ok()),
        Some("Accept-Encoding, x-opencode-directory")
    );
    let body = axum::body::to_bytes(first.into_body(), 4096).await.unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), json!({"data": [{"id": "m1"}]}));
    assert!(h.app.native.current(&endpoint));

    let mut conditional = h.get_req("/api/model", None, None);
    conditional.headers_mut().insert(header::IF_NONE_MATCH, HeaderValue::from_static(r#"W/"model-v1""#));
    let second = proxy::relay(State(h.app.clone()), conditional).await.unwrap();
    assert_eq!(second.status(), Status::NOT_MODIFIED);
    assert_eq!(second.headers().get(header::ETAG).and_then(|v| v.to_str().ok()), Some(r#"W/"model-v1""#));
    assert_eq!(second.headers().get(header::CACHE_CONTROL).and_then(|v| v.to_str().ok()), Some("no-cache"));
    assert_eq!(
        second.headers().get(header::VARY).and_then(|v| v.to_str().ok()),
        Some("Accept-Encoding, x-opencode-directory")
    );
    let empty = axum::body::to_bytes(second.into_body(), 4096).await.unwrap();
    assert!(empty.is_empty(), "304 Not Modified must have an empty body");
    assert!(h.app.native.current(&endpoint), "304 Not Modified on catalog route must not invalidate endpoint");

    server.abort();
}
