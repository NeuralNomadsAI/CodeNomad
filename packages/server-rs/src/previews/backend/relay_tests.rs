use super::relay_request;
use axum::http::{HeaderMap, Method};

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
}
