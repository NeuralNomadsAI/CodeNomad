use super::allowed;
use axum::http::Method;

#[test]
fn encoded_names_pass_and_encoded_routes_do_not_escape() {
    for path in [
        "/api/workspaces/ws-1/worktrees/fix%20login",
        "/api/storage/instances/C%3A%5Cwork%5Capp",
        "/api/workspaces/ws-1/session-media/ses%2F1/msg%231/part/state/file",
    ] {
        assert!(allowed(&Method::GET, path), "{path}");
    }
    for path in [
        "/api/workspaces/%2e%2e/meta",
        "/api/workspaces/a%2Fb",
        "/api/workspaces/a%5Cb",
        "/api/workspaces/a\\b",
        "/api/workspaces/%2",
        "/api//meta/%252e",
        "/api/backends/other/api/meta",
        "/api/remote-control/pair",
    ] {
        assert!(!allowed(&Method::GET, path), "{path}");
    }
}
