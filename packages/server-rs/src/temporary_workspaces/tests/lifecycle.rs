use std::{fs, path::Path};

use axum::http::StatusCode as Status;
use serde_json::{Value, json};
use uuid::Uuid;

use super::Harness;

#[tokio::test]
async fn create_open_delete_retains_folder_and_keep_clears_temporary_flag() {
    let h = Harness::new(true).await;
    let sub = h.app.events.subscribe();

    let meta_body: Value = h.client.get(format!("{}/api/meta", h.base)).send().await.unwrap().json().await.unwrap();
    assert!(meta_body["capabilities"].as_array().unwrap().iter().any(|c| c == "temporary-workspaces"));

    let created = h.client.post(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap();
    assert_eq!(created.status(), Status::CREATED);
    let created_body: Value = created.json().await.unwrap();
    let folder = created_body["path"].as_str().unwrap().to_owned();
    assert_eq!(created_body["supportsCancelAndAbandon"], true);
    assert_eq!(Path::new(&folder).parent(), Some(h.app.temporary_workspaces.as_ref().unwrap().root()));

    let events = h.drain_events(&sub);
    assert!(events.iter().any(|e| e["type"] == "workspace.temporaryChanged" && e["folders"] == json!([folder])));

    fs::write(Path::new(&folder).join("draft.txt"), "keep me").unwrap();

    // Open two tabs on the same temporary folder; closing one with DELETE retains folder and emits temporaryRetained.
    let closing = h.open_workspace(&folder, None).await;
    assert_eq!(closing["temporary"], true);
    let peer = h.open_workspace(&folder, None).await;
    assert_eq!(peer["temporary"], true);
    let _ = h.drain_events(&sub);

    let del =
        h.client.delete(format!("{}/api/workspaces/{}", h.base, closing["id"].as_str().unwrap())).send().await.unwrap();
    assert_eq!(del.status(), Status::NO_CONTENT);
    let events = h.drain_events(&sub);
    assert!(events.iter().any(|e| {
        e["type"] == "workspace.stopped" && e["workspaceId"] == closing["id"] && e["temporaryRetained"] == true
    }));
    assert_eq!(fs::read_to_string(Path::new(&folder).join("draft.txt")).unwrap(), "keep me");

    // Keep unregisters the folder, clears `temporary` on open tab, leaves files intact, and emits temporaryChanged.
    let kept =
        h.client.post(format!("{}/api/workspaces/{}/keep", h.base, peer["id"].as_str().unwrap())).send().await.unwrap();
    assert_eq!(kept.status(), Status::NO_CONTENT);
    let peer_after: Value = h
        .client
        .get(format!("{}/api/workspaces/{}", h.base, peer["id"].as_str().unwrap()))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(peer_after.get("temporary").is_none());
    assert!(Path::new(&folder).is_dir());

    let events = h.drain_events(&sub);
    assert!(events.iter().any(|e| e["type"] == "workspace.temporaryChanged" && e["folders"] == json!([])));

    // Second keep fails with 400 temporary_not_temporary; unknown workspace fails with 404 temporary_not_found.
    let again =
        h.client.post(format!("{}/api/workspaces/{}/keep", h.base, peer["id"].as_str().unwrap())).send().await.unwrap();
    assert_eq!(again.status(), Status::BAD_REQUEST);
    assert_eq!(again.json::<Value>().await.unwrap()["error"], "temporary_not_temporary");

    let missing = h.client.post(format!("{}/api/workspaces/{}/keep", h.base, Uuid::new_v4())).send().await.unwrap();
    assert_eq!(missing.status(), Status::NOT_FOUND);
    assert_eq!(missing.json::<Value>().await.unwrap()["error"], "temporary_not_found");
}

#[tokio::test]
async fn abandon_validates_state_cancels_creation_request_and_removes_only_empty_folder() {
    let h = Harness::new(true).await;
    let sub = h.app.events.subscribe();

    let create_temp = || async {
        let resp: Value =
            h.client.post(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap().json().await.unwrap();
        resp["path"].as_str().unwrap().to_owned()
    };

    let unused = create_temp().await;
    let non_empty = create_temp().await;
    let open = create_temp().await;
    let pending = create_temp().await;

    fs::write(Path::new(&non_empty).join("notes.md"), "keep me").unwrap();
    let _open_ws = h.open_workspace(&open, None).await;
    let _pending_ws = h.open_workspace(&pending, Some("pending-request")).await;
    let _ = h.drain_events(&sub);

    // Unregistered folder -> 400 temporary_not_temporary.
    let bad = h
        .client
        .post(format!("{}/api/workspaces/temporary/abandon", h.base))
        .json(&json!({ "path": h.root }))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), Status::BAD_REQUEST);
    assert_eq!(bad.json::<Value>().await.unwrap()["error"], "temporary_not_temporary");

    // Non-empty folder -> 409 temporary_not_empty.
    let full = h
        .client
        .post(format!("{}/api/workspaces/temporary/abandon", h.base))
        .json(&json!({ "path": non_empty }))
        .send()
        .await
        .unwrap();
    assert_eq!(full.status(), Status::CONFLICT);
    assert_eq!(full.json::<Value>().await.unwrap()["error"], "temporary_not_empty");

    // Open in tab -> 409 temporary_open_elsewhere (including case-differing path on Windows).
    let open_probe = if cfg!(windows) { open.to_uppercase() } else { open.clone() };
    let conflict = h
        .client
        .post(format!("{}/api/workspaces/temporary/abandon", h.base))
        .json(&json!({ "path": open_probe }))
        .send()
        .await
        .unwrap();
    assert_eq!(conflict.status(), Status::CONFLICT);
    assert_eq!(conflict.json::<Value>().await.unwrap()["error"], "temporary_open_elsewhere");

    // Unused empty folder -> 204 and deleted from disk & registry.
    let ok = h
        .client
        .post(format!("{}/api/workspaces/temporary/abandon", h.base))
        .json(&json!({ "path": unused }))
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), Status::NO_CONTENT);
    assert!(!Path::new(&unused).exists());

    // Pending workspace abandoned with requestId -> cancels creation, closes tab, removes empty folder.
    let cancelled = h
        .client
        .post(format!("{}/api/workspaces/temporary/abandon", h.base))
        .json(&json!({ "path": pending, "requestId": "pending-request" }))
        .send()
        .await
        .unwrap();
    assert_eq!(cancelled.status(), Status::NO_CONTENT);
    assert!(!Path::new(&pending).exists());

    let listed: Value =
        h.client.get(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap().json().await.unwrap();
    assert_eq!(listed["folders"], json!([non_empty, open]));
}

#[tokio::test]
async fn projects_open_rechecks_directory_after_location_read() {
    let h = Harness::new(true).await;
    let path = h.root.join("project");
    fs::create_dir(&path).unwrap();
    let changed = path.clone();
    h.mock.lock().unwrap().on_location = Some(Box::new(move || {
        fs::remove_dir(&changed).unwrap();
        fs::write(&changed, "regular file").unwrap();
    }));
    let res = h.client.post(format!("{}/api/workspaces", h.base)).json(&json!({"path":path})).send().await.unwrap();
    assert!(path.is_file());
    assert_eq!(res.status(), Status::BAD_REQUEST);
    assert!(h.app.inner.lock().unwrap().workspaces.is_empty());
}
