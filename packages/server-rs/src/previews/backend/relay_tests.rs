use super::{allowed, relay_permission_review_response_header, relay_request};
use axum::http::{HeaderMap, Method};

#[test]
fn panel_scripts_saved_relay_allows_exact_surface() {
    for (method, path) in [
        (Method::GET, "/api/panel-scripts"),
        (Method::POST, "/api/panel-scripts"),
        (Method::POST, "/api/panel-scripts/inspect"),
        (Method::GET, "/api/panel-scripts/catalog"),
        (Method::POST, "/api/panel-scripts/catalog/install"),
        (Method::GET, "/api/panel-scripts/integrations"),
        (Method::POST, "/api/panel-scripts/integrations/install"),
        (Method::PATCH, "/api/panel-scripts/neuralnomads.design"),
        (Method::DELETE, "/api/panel-scripts/neuralnomads.design"),
        (Method::GET, "/api/panel-scripts/neuralnomads.design/sources"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/call"),
        (Method::PUT, "/api/panel-scripts/neuralnomads.design/data"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/worktree"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/viewport-frame"),
    ] {
        assert!(allowed(&method, path), "{method} {path} should be allowed");
    }
    for (method, path) in [
        (Method::DELETE, "/api/panel-scripts"),
        (Method::GET, "/api/panel-scripts/inspect"),
        (Method::POST, "/api/panel-scripts/catalog"),
        (Method::GET, "/api/panel-scripts/catalog/install"),
        (Method::POST, "/api/panel-scripts/integrations"),
        (Method::GET, "/api/panel-scripts/integrations/install"),
        (Method::GET, "/api/panel-scripts/neuralnomads.design"),
        (Method::PUT, "/api/panel-scripts/neuralnomads.design"),
        (Method::PATCH, "/api/panel-scripts/catalog"),
        (Method::PATCH, "/api/panel-scripts/a..b"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/sources"),
        (Method::GET, "/api/panel-scripts/neuralnomads.design/call"),
        (Method::GET, "/api/panel-scripts/neuralnomads.design/data"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/data"),
        (Method::DELETE, "/api/panel-scripts/neuralnomads.design/data"),
        (Method::POST, "/api/panel-scripts/neuralnomads.design/unknown"),
    ] {
        assert!(!allowed(&method, path), "{method} {path} should be rejected");
    }
}

#[test]
fn permission_review_and_diff_headers_are_scoped_to_session_permission_routes() {
    const DIFF: &str = "x-codenomad-permission-diff";
    const REVIEW: &str = "x-codenomad-permission-review";
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let origin = reqwest::Url::parse("https://saved.example.test").unwrap();
    let forward = |method: Method, path: &str, pairs: &[(&str, &str)]| {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers
                .append(axum::http::header::HeaderName::from_bytes(name.as_bytes()).unwrap(), value.parse().unwrap());
        }
        let target = origin.join(path).unwrap();
        let req = relay_request(&client, &method, target, "fixture", &headers, false).build().unwrap();
        let get = |name: &str| req.headers().get(name).map(|v| v.to_str().unwrap().to_owned());
        (get(REVIEW), get(DIFF), get("x-codenomad-permission-other"))
    };

    let list = "/workspaces/ws-1/instance/api/session/ses_1/permission";
    let reply = "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1/reply";
    for path in [list, "/workspaces/ws-1/instance/api/session/ses_1/permission/"] {
        assert_eq!(
            forward(Method::GET, path, &[(DIFF, "summary-v1"), (REVIEW, "v1"), ("x-codenomad-permission-other", "1")]),
            (None, Some("summary-v1".into()), None),
            "GET {path}"
        );
    }
    for path in [reply, "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1/reply/"] {
        assert_eq!(
            forward(Method::POST, path, &[(REVIEW, "v1"), (DIFF, "deadbeef"), ("x-codenomad-permission-other", "1")]),
            (Some("v1".into()), Some("deadbeef".into()), None),
            "POST {path}"
        );
    }
    assert_eq!(forward(Method::POST, reply, &[(REVIEW, "v1")]), (Some("v1".into()), None, None));

    // Counter-proofs: HEAD, duplicate/unsupported GET, double slashes, detail GET, global/active, other routes.
    assert_eq!(forward(Method::GET, list, &[(DIFF, "summary-v1"), (DIFF, "summary-v1")]), (None, None, None));
    assert_eq!(forward(Method::GET, list, &[(DIFF, "other")]), (None, None, None));
    for (method, path) in [
        (Method::HEAD, list),
        (Method::GET, "/workspaces/ws-1/instance/api/session/ses_1/permission//"),
        (Method::GET, "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1"),
        (Method::GET, "/workspaces/ws-1/instance/api/session/global/permission"),
        (Method::GET, "/workspaces/ws-1/instance/api/session/active/permission"),
        (Method::GET, reply),
        (Method::POST, list),
        (Method::POST, "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1/reply//"),
        (Method::POST, "/workspaces/ws-1/instance/api/session/ses_1/permission//per_1/reply"),
        (Method::POST, "/workspaces/ws-1/instance/api/session/global/permission/per_1/reply"),
        (Method::POST, "/workspaces/ws-1/instance/api/session/active/permission/per_1/reply"),
        (Method::POST, "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1/reply/extra"),
        (Method::POST, "/workspaces/ws-1/instance/api/session/ses_1/message"),
        (Method::GET, "/api/workspaces/ws-1/worktrees/root/git-status"),
    ] {
        assert_eq!(
            forward(method.clone(), path, &[(REVIEW, "v1"), (DIFF, "summary-v1")]),
            (None, None, None),
            "{method} {path}"
        );
    }

    // Reply forwards v2 review version + v2:<sha256> proof.
    let v2_proof = format!("v2:{}", "a".repeat(64));
    assert_eq!(
        forward(Method::POST, reply, &[(REVIEW, "v2"), (DIFF, &v2_proof)]),
        (Some("v2".into()), Some(v2_proof), None)
    );
}

#[test]
fn permission_review_v2_response_header_is_scoped_to_session_permission_reads() {
    const REVIEW: &str = "x-codenomad-permission-review";
    let relay_resp = |method: Method, path: &str, values: &[&str]| {
        let mut upstream = HeaderMap::new();
        for value in values {
            upstream.append(REVIEW, value.parse().unwrap());
        }
        let mut out = HeaderMap::new();
        relay_permission_review_response_header(&method, path, &upstream, &mut out);
        out.get(REVIEW).map(|v| v.to_str().unwrap().to_owned())
    };

    for path in [
        "/workspaces/ws-1/instance/api/session/ses_1/permission",
        "/workspaces/ws-1/instance/api/session/ses_1/permission/",
        "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1",
        "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1/",
    ] {
        assert_eq!(relay_resp(Method::GET, path, &["v2"]), Some("v2".into()), "GET {path}");
        assert_eq!(relay_resp(Method::GET, path, &["v1"]), None, "v1 not forwarded on {path}");
        assert_eq!(relay_resp(Method::GET, path, &["v2", "v2"]), None, "duplicate not forwarded on {path}");
        assert_eq!(relay_resp(Method::HEAD, path, &["v2"]), None, "HEAD not forwarded on {path}");
    }
    for (method, path) in [
        (Method::GET, "/workspaces/ws-1/instance/api/session/global/permission"),
        (Method::GET, "/workspaces/ws-1/instance/api/session/active/permission"),
        (Method::GET, "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1/reply"),
        (Method::GET, "/workspaces/ws-1/instance/api/session/ses_1/permission//"),
        (Method::GET, "/workspaces/ws-1/instance/api/session/ses_1/form"),
        (Method::POST, "/workspaces/ws-1/instance/api/session/ses_1/permission/per_1/reply"),
    ] {
        assert_eq!(relay_resp(method.clone(), path, &["v2"]), None, "{method} {path}");
    }
}
