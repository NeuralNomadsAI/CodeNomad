use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use serde_json::json;

use super::{TestServer, test_backend};
use crate::agent_api::{
    MAX_SAVED_PERMISSIONS_ITEMS, SavedPermission, SavedPermissions, SavedPermissionsError,
};

fn test_rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn saved_permissions_works_without_session_and_preserves_project_id_when_empty() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let seen_srv = seen.clone();
    let server = TestServer::spawn(move |line, _| {
        seen_srv.lock().unwrap().push(line.clone());
        if line.contains("directory=") {
            json!({
                "projectId": "proj_alpha",
                "items": []
            })
            .to_string()
        } else {
            json!({
                "projectId": "proj_alpha",
                "items": [{
                    "id": "psv_1",
                    "action": "edit",
                    "resource": "src/*",
                    "createdMs": 1700000001000u64,
                    "updatedMs": 1700000002000u64
                }]
            })
            .to_string()
        }
    });

    // Empty session is explicitly valid: saved permissions do not require a session.
    let backend = test_backend(server.addr, "");
    let rt = test_rt();

    let root = rt.block_on(backend.saved_permissions(None)).unwrap();
    assert_eq!(
        root,
        SavedPermissions {
            project_id: "proj_alpha".into(),
            items: vec![SavedPermission {
                id: "psv_1".into(),
                action: "edit".into(),
                resource: "src/*".into(),
                created_ms: 1700000001000,
                updated_ms: 1700000002000,
            }],
        }
    );

    let wt = rt
        .block_on(backend.saved_permissions(Some("/repo/wt")))
        .unwrap();
    assert_eq!(
        wt,
        SavedPermissions {
            project_id: "proj_alpha".into(),
            items: vec![],
        }
    );

    let lines = seen.lock().unwrap();
    assert_eq!(lines.len(), 2);
    assert!(lines[0].starts_with("GET /api/workspaces/ws1/permission/saved HTTP/"));
    assert!(
        lines[1]
            .starts_with("GET /api/workspaces/ws1/permission/saved?directory=%2Frepo%2Fwt HTTP/")
    );
}

#[test]
fn saved_permissions_rejects_invalid_directory_without_network_io() {
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_srv = hits.clone();
    let server = TestServer::spawn(move |_, _| {
        hits_srv.fetch_add(1, Ordering::SeqCst);
        json!({ "projectId": "proj_alpha", "items": [] }).to_string()
    });
    let backend = test_backend(server.addr, "");
    let rt = test_rt();

    let err = rt
        .block_on(backend.saved_permissions(Some("relative/path")))
        .unwrap_err();
    assert!(matches!(
        err.downcast_ref::<SavedPermissionsError>(),
        Some(SavedPermissionsError::InvalidRequest(_))
    ));
    assert_eq!(hits.load(Ordering::SeqCst), 0);
}

#[test]
fn saved_permissions_distinguishes_all_http_error_categories() {
    let rt = test_rt();
    let cases: Vec<(&'static str, String, fn(&SavedPermissionsError) -> bool)> = vec![
        (
            "404 Not Found",
            json!({ "message": "Not Found" }).to_string(),
            |e| matches!(e, SavedPermissionsError::Unavailable),
        ),
        (
            "404 Not Found",
            json!({ "error": "Workspace not found" }).to_string(),
            |e| matches!(e, SavedPermissionsError::WorkspaceUnavailable),
        ),
        ("405 Method Not Allowed", json!({}).to_string(), |e| {
            matches!(e, SavedPermissionsError::Unavailable)
        }),
        (
            "501 Not Implemented",
            json!({ "error": "Unsupported", "code": "unsupported" }).to_string(),
            |e| matches!(e, SavedPermissionsError::Unavailable),
        ),
        (
            "401 Unauthorized",
            json!({ "error": "Unauthorized" }).to_string(),
            |e| matches!(e, SavedPermissionsError::Unauthorized),
        ),
        (
            "403 Forbidden",
            json!({ "error": "Location does not belong to workspace" }).to_string(),
            |e| matches!(e, SavedPermissionsError::Forbidden(_)),
        ),
        (
            "413 Payload Too Large",
            json!({ "error": "Too large", "code": "too_large" }).to_string(),
            |e| matches!(e, SavedPermissionsError::TooLarge),
        ),
        (
            "400 Bad Request",
            json!({ "error": "Invalid query" }).to_string(),
            |e| matches!(e, SavedPermissionsError::InvalidRequest(_)),
        ),
        (
            "503 Service Unavailable",
            json!({ "error": "Saved permissions unavailable" }).to_string(),
            |e| matches!(e, SavedPermissionsError::TemporaryUnavailable(_)),
        ),
        (
            "507 Insufficient Storage",
            json!({ "error": "Backend storage full" }).to_string(),
            |e| matches!(e, SavedPermissionsError::TemporaryUnavailable(_)),
        ),
    ];

    for (status, body, check) in cases {
        let body_clone = body.clone();
        let server = TestServer::spawn_with_status(move |_, _| (status, body_clone.clone()));
        let backend = test_backend(server.addr, "");
        let err = rt.block_on(backend.saved_permissions(None)).unwrap_err();
        let typed = err
            .downcast_ref::<SavedPermissionsError>()
            .unwrap_or_else(|| panic!("expected SavedPermissionsError for {status}/{body}"));
        assert!(
            check(typed),
            "unexpected error {typed:?} for {status}/{body}"
        );
    }
}

#[test]
fn saved_permissions_returns_too_large_for_oversized_body_or_item_count() {
    let rt = test_rt();

    // Exceeds item count cap (2001 > MAX_SAVED_PERMISSIONS_ITEMS).
    let rows: Vec<_> = (0..=MAX_SAVED_PERMISSIONS_ITEMS)
        .map(|i| {
            json!({
                "id": format!("psv_{i}"),
                "action": "edit",
                "resource": "a",
                "createdMs": 1,
                "updatedMs": 1
            })
        })
        .collect();
    let body = json!({ "projectId": "proj_alpha", "items": rows }).to_string();
    let server = TestServer::spawn(move |_, _| body.clone());
    let backend = test_backend(server.addr, "");
    let err = rt.block_on(backend.saved_permissions(None)).unwrap_err();
    assert_eq!(
        err.downcast_ref::<SavedPermissionsError>(),
        Some(&SavedPermissionsError::TooLarge)
    );

    // Exceeds 2 MiB wire cap.
    let huge = format!(
        "{{\"projectId\":\"proj_alpha\",\"items\":[{{\"id\":\"psv_1\",\"action\":\"edit\",\"resource\":\"{}\",\"createdMs\":1,\"updatedMs\":1}}]}}",
        "x".repeat(2 * 1024 * 1024 + 32)
    );
    let server2 = TestServer::spawn(move |_, _| huge.clone());
    let backend2 = test_backend(server2.addr, "");
    let err2 = rt.block_on(backend2.saved_permissions(None)).unwrap_err();
    assert_eq!(
        err2.downcast_ref::<SavedPermissionsError>(),
        Some(&SavedPermissionsError::TooLarge)
    );
}

#[test]
fn saved_permissions_rejects_malformed_or_divergent_project_payloads() {
    let rt = test_rt();
    let invalid_bodies = [
        json!({ "projectId": "", "items": [] }).to_string(),
        json!({ "projectId": "proj_alpha", "items": [{ "id": "psv_1", "projectId": "proj_other", "action": "edit", "resource": "a", "createdMs": 1, "updatedMs": 1 }] }).to_string(),
        json!({ "projectId": "proj_alpha", "items": [{ "id": "psv_1", "projectId": "proj_alpha", "projectID": "proj_other", "action": "edit", "resource": "a", "createdMs": 1, "updatedMs": 1 }] }).to_string(),
        json!({ "projectId": " proj_alpha ", "items": [] }).to_string(),
        json!({ "projectId": "proj_alpha", "items": [{ "id": "psv_1", "action": "edit", "resource": "a", "createdMs": "bad", "updatedMs": 1 }] }).to_string(),
        json!({ "projectId": "proj_alpha", "items": [{ "id": "psv_1", "action": "edit", "resource": "a", "createdMs": 9_007_199_254_740_992u64, "updatedMs": 1 }] }).to_string(),
        "not-json".to_owned(),
    ];
    for body in invalid_bodies {
        let server = TestServer::spawn(move |_, _| body.clone());
        let backend = test_backend(server.addr, "");
        let err = rt.block_on(backend.saved_permissions(None)).unwrap_err();
        assert_eq!(
            err.downcast_ref::<SavedPermissionsError>(),
            Some(&SavedPermissionsError::UnexpectedResponse)
        );
    }

    let unauth: crate::history::Error = SavedPermissionsError::Unauthorized.into();
    assert!(crate::http::is_unauthorized(&unauth));
    assert!(crate::http::authentication_expired(&unauth));
}
