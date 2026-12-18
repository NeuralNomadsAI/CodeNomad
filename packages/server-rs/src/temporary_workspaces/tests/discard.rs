use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::Ordering},
    time::Duration,
};

use axum::{
    body::Bytes,
    extract::{Path as RoutePath, State},
    http::{HeaderMap, StatusCode as Status},
};
use serde_json::{Value, json};

use super::super::{FAIL_NEXT_REMOVE, handlers::discard};
use super::Harness;

#[tokio::test]
async fn discard_enforces_only_if_empty_atomicity_guards_null_body_and_failed_removal_retention() {
    let h = Harness::new(true).await;
    let create_temp = || async {
        h.client
            .post(format!("{}/api/workspaces/temporary", h.base))
            .send()
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap()["path"]
            .as_str()
            .unwrap()
            .to_owned()
    };

    let folder = create_temp().await;
    let ws = h.open_workspace(&folder, None).await;
    let id = ws["id"].as_str().unwrap();

    // 0. Non-object JSON bodies and non-JSON Content-Type (e.g. `text/plain` with `{}` / `null`)
    // are rejected without touching sessions, tabs or files.
    for (ct, invalid_body, expected) in [
        ("application/json", "[]", Status::BAD_REQUEST),
        ("application/json", "[true]", Status::BAD_REQUEST),
        ("application/json", "\"yes\"", Status::BAD_REQUEST),
        ("application/json", "123", Status::BAD_REQUEST),
        ("application/json", "true", Status::BAD_REQUEST),
        ("application/json", "{\"onlyIfEmpty\":\"yes\"}", Status::BAD_REQUEST),
        ("text/plain", "{}", Status::BAD_REQUEST),
        ("text/plain", "null", Status::BAD_REQUEST),
        ("application/octet-stream", "{}", Status::UNSUPPORTED_MEDIA_TYPE),
    ] {
        let bad = h
            .client
            .post(format!("{}/api/workspaces/{id}/discard", h.base))
            .header("content-type", ct)
            .body(invalid_body)
            .send()
            .await
            .unwrap();
        assert_eq!(bad.status(), expected, "expected {expected} for {ct} body {invalid_body}");
    }
    assert!(h.app.workspace(id).is_ok());
    assert!(Path::new(&folder).is_dir());

    // 1. onlyIfEmpty refuses conversations.
    h.mock.lock().unwrap().sessions = vec![json!({ "id": "ses_root", "location": { "directory": folder } })];
    let has_conv = h
        .client
        .post(format!("{}/api/workspaces/{id}/discard", h.base))
        .json(&json!({ "onlyIfEmpty": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(has_conv.status(), Status::CONFLICT);
    assert_eq!(has_conv.json::<Value>().await.unwrap()["error"], "temporary_has_conversations");

    // 2. onlyIfEmpty refuses files created AFTER the initial read_dir check without deleting the file or closing the tab.
    h.mock.lock().unwrap().sessions.clear();
    let late_file = Path::new(&folder).join("arrived-late.txt");
    let late_clone = late_file.clone();
    h.mock.lock().unwrap().on_active = Some(Box::new(move || {
        let _ = fs::write(&late_clone, "must survive");
    }));
    let late_res = h
        .client
        .post(format!("{}/api/workspaces/{id}/discard", h.base))
        .json(&json!({ "onlyIfEmpty": true }))
        .send()
        .await
        .unwrap();
    h.mock.lock().unwrap().on_active = None;
    assert_eq!(late_res.status(), Status::CONFLICT);
    assert_eq!(late_res.json::<Value>().await.unwrap()["error"], "temporary_not_empty");
    assert_eq!(fs::read_to_string(&late_file).unwrap(), "must survive");
    assert!(h.app.workspace(id).is_ok());

    // 3. Running session blocks discard without removing anything.
    h.mock.lock().unwrap().sessions = vec![json!({ "id": "ses_root", "location": { "directory": folder } })];
    h.mock.lock().unwrap().active.insert("ses_root".into(), json!({ "type": "busy" }));
    let running = h.client.post(format!("{}/api/workspaces/{id}/discard", h.base)).send().await.unwrap();
    assert_eq!(running.status(), Status::CONFLICT);
    assert_eq!(running.json::<Value>().await.unwrap()["error"], "temporary_running");
    h.mock.lock().unwrap().active.clear();

    // 4. Technical schedule carrier blocks discard before deleting ANY session or folder.
    h.mock.lock().unwrap().sessions = vec![
        json!({ "id": "ses_ordinary", "location": { "directory": folder } }),
        json!({ "id": "ses_carrier", "title": "Mission schedule carrier", "location": { "directory": folder } }),
    ];
    let carrier = h.client.post(format!("{}/api/workspaces/{id}/discard", h.base)).send().await.unwrap();
    assert_eq!(carrier.status(), Status::FORBIDDEN);
    assert!(h.mock.lock().unwrap().removed.is_empty());
    assert!(Path::new(&folder).is_dir());

    // 5. Duplicate open tab (and descendant tab) blocks discard without removing anything.
    let nested = Path::new(&folder).join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("script.py"), "print(1)").unwrap();
    let desc = h.open_workspace(&nested.to_string_lossy(), None).await;
    let dup_res = h.client.post(format!("{}/api/workspaces/{id}/discard", h.base)).send().await.unwrap();
    assert_eq!(dup_res.status(), Status::CONFLICT);
    assert_eq!(dup_res.json::<Value>().await.unwrap()["error"], "temporary_open_elsewhere");
    assert!(h.mock.lock().unwrap().removed.is_empty());

    let del_desc =
        h.client.delete(format!("{}/api/workspaces/{}", h.base, desc["id"].as_str().unwrap())).send().await.unwrap();
    assert_eq!(del_desc.status(), Status::NO_CONTENT);

    // 6. Full discard with JSON `null` body removes sessions deepest-first, ignores 404, skips foreign, removes folder.
    h.mock.lock().unwrap().sessions = vec![
        json!({ "id": "ses_root", "location": { "directory": folder } }),
        json!({ "id": "ses_child", "parentID": "ses_root", "location": { "directory": folder } }),
        json!({ "id": "ses_already_gone", "parentID": "ses_child", "location": { "directory": nested } }),
        json!({ "id": "ses_foreign", "location": { "directory": h.root } }),
    ];

    let sub = h.app.events.subscribe();
    let ok = h
        .client
        .post(format!("{}/api/workspaces/{id}/discard", h.base))
        .header("content-type", "application/json")
        .body("null")
        .send()
        .await
        .unwrap();
    assert_eq!(ok.status(), Status::NO_CONTENT);
    assert_eq!(h.mock.lock().unwrap().removed, vec!["ses_already_gone", "ses_child", "ses_root"]);
    assert!(!Path::new(&folder).exists());
    assert!(h.app.workspace(id).is_err());

    let events = h.drain_events(&sub);
    let stopped = events
        .iter()
        .find(|e| e["type"] == "workspace.stopped" && e["workspaceId"] == id)
        .expect("workspace.stopped event");
    assert!(stopped.get("temporaryRetained").is_none());
    assert!(events.iter().any(|e| e["type"] == "workspace.temporaryChanged" && e["folders"] == json!([])));

    // 7. Subfolder conversations, `location.workspaceID` sessions, external moved descendants,
    // and malformed/repeated pagination cursors are handled strictly without silent deletion.
    let ws_id_folder = create_temp().await;
    let ws_sub = Path::new(&ws_id_folder).join("sub");
    fs::create_dir_all(&ws_sub).unwrap();
    let ws_id_open = h.open_workspace(&ws_id_folder, None).await;
    let ws_id = ws_id_open["id"].as_str().unwrap();
    {
        let mut mock = h.mock.lock().unwrap();
        mock.sessions = vec![
            json!({
                "id": "ses_with_wsid",
                "location": { "directory": ws_sub, "workspaceID": "wrk_1" }
            }),
            json!({
                "id": "ses_moved_child",
                "parentID": "ses_with_wsid",
                "location": { "directory": h.root }
            }),
        ];
        mock.repeat_cursor = true;
    }
    let bad_cursor = h.client.post(format!("{}/api/workspaces/{ws_id}/discard", h.base)).send().await.unwrap();
    assert_eq!(bad_cursor.status(), Status::BAD_GATEWAY);
    assert!(Path::new(&ws_id_folder).exists(), "repeated cursor must abort before deletion");

    {
        let mut mock = h.mock.lock().unwrap();
        mock.repeat_cursor = false;
        mock.malformed_cursor = true;
    }
    let empty_next = h.client.post(format!("{}/api/workspaces/{ws_id}/discard", h.base)).send().await.unwrap();
    assert_eq!(empty_next.status(), Status::BAD_GATEWAY);
    assert!(Path::new(&ws_id_folder).exists(), "empty next cursor must abort before deletion");

    h.mock.lock().unwrap().malformed_cursor = false;
    // With `sub/` present on disk, `onlyIfEmpty` fast-fails before scanning sessions.
    let blocked_dir = h
        .client
        .post(format!("{}/api/workspaces/{ws_id}/discard", h.base))
        .json(&json!({ "onlyIfEmpty": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_dir.status(), Status::CONFLICT);
    assert_eq!(blocked_dir.json::<Value>().await.unwrap()["error"], "temporary_not_empty");

    // Once the folder is empty on disk, `onlyIfEmpty` still discovers subfolder + `workspaceID` sessions.
    fs::remove_dir(&ws_sub).unwrap();
    let blocked_wsid = h
        .client
        .post(format!("{}/api/workspaces/{ws_id}/discard", h.base))
        .json(&json!({ "onlyIfEmpty": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(blocked_wsid.status(), Status::CONFLICT);
    assert_eq!(blocked_wsid.json::<Value>().await.unwrap()["error"], "temporary_has_conversations");
    fs::create_dir_all(&ws_sub).unwrap();

    // External moved descendant missed by global pagination is still discovered via `parentID=`
    // BFS and blocks full discard so recursive native delete never wipes a foreign child.
    {
        let mut mock = h.mock.lock().unwrap();
        mock.sessions = vec![json!({
            "id": "ses_with_wsid",
            "location": { "directory": ws_sub, "workspaceID": "wrk_1" }
        })];
        mock.parent_only_sessions = vec![json!({
            "id": "ses_moved_child",
            "parentID": "ses_with_wsid",
            "location": { "directory": h.root }
        })];
        mock.removed.clear();
    }
    let blocked_ext = h.client.post(format!("{}/api/workspaces/{ws_id}/discard", h.base)).send().await.unwrap();
    assert_eq!(blocked_ext.status(), Status::CONFLICT);
    assert_eq!(blocked_ext.json::<Value>().await.unwrap()["error"], "temporary_open_elsewhere");
    assert!(h.mock.lock().unwrap().removed.is_empty());
    assert!(Path::new(&ws_id_folder).exists());

    // Malformed `/api/session/active` (`{"data": null}`) fails closed with 502 instead of deleting.
    {
        let mut mock = h.mock.lock().unwrap();
        mock.parent_only_sessions.clear();
        mock.malformed_active = true;
    }
    let bad_active = h.client.post(format!("{}/api/workspaces/{ws_id}/discard", h.base)).send().await.unwrap();
    assert_eq!(bad_active.status(), Status::BAD_GATEWAY);
    assert!(Path::new(&ws_id_folder).exists());

    // Once only the subfolder session remains and active response is valid, full discard succeeds.
    {
        let mut mock = h.mock.lock().unwrap();
        mock.malformed_active = false;
        mock.session_list_queries.clear();
    }
    let full_wsid = h.client.post(format!("{}/api/workspaces/{ws_id}/discard", h.base)).send().await.unwrap();
    assert_eq!(full_wsid.status(), Status::NO_CONTENT);
    assert_eq!(h.mock.lock().unwrap().removed, vec!["ses_with_wsid"]);
    {
        let queries = h.mock.lock().unwrap().session_list_queries.clone();
        assert!(queries.iter().any(|q| q.contains("order=asc") && q.contains("limit=200") && !q.contains("parentID=")));
        assert!(
            queries.iter().any(|q| {
                q.contains("parentID=ses_with_wsid") && q.contains("order=asc") && q.contains("limit=200")
            })
        );
    }
    assert!(!Path::new(&ws_id_folder).exists());

    // 7b. Swapping the temporary folder with a different directory before discard fails with 409
    // BEFORE deleting any conversations, closing the tab, or touching the replacement directory.
    let swapped = create_temp().await;
    let swapped_ws = h.open_workspace(&swapped, None).await;
    let swapped_id = swapped_ws["id"].as_str().unwrap();
    {
        let mut mock = h.mock.lock().unwrap();
        mock.sessions = vec![json!({ "id": "ses_survive_swap", "location": { "directory": swapped } })];
        mock.removed.clear();
    }
    let parked_dir = h._dir.0.join("parked-swapped");
    fs::rename(&swapped, &parked_dir).unwrap();
    fs::create_dir(&swapped).unwrap();
    fs::write(Path::new(&swapped).join("precious.txt"), "do not delete").unwrap();
    let swap_conflict = h.client.post(format!("{}/api/workspaces/{swapped_id}/discard", h.base)).send().await.unwrap();
    assert_eq!(swap_conflict.status(), Status::CONFLICT);
    assert!(
        h.mock.lock().unwrap().removed.is_empty(),
        "conversations must not be deleted when folder identity already changed"
    );
    assert!(h.app.workspace(swapped_id).is_ok(), "tab must remain open on pre-delete identity conflict");
    assert_eq!(fs::read_to_string(Path::new(&swapped).join("precious.txt")).unwrap(), "do not delete");

    // 8. A failed folder removal leaves the occurrence available for retry.
    h.mock.lock().unwrap().sessions.clear();
    let stuck = create_temp().await;
    let stuck_ws = h.open_workspace(&stuck, None).await;
    let stuck_id = stuck_ws["id"].as_str().unwrap();
    FAIL_NEXT_REMOVE.store(true, Ordering::SeqCst);
    let failed = h.client.post(format!("{}/api/workspaces/{stuck_id}/discard", h.base)).send().await.unwrap();
    assert_eq!(failed.status(), Status::INTERNAL_SERVER_ERROR);
    assert!(h.app.workspace(stuck_id).is_ok(), "the restored tab needs its existing workspace ID");
    assert!(
        h.app.temporary_workspaces.as_ref().unwrap().has(Path::new(&stuck)),
        "folder must stay registered when folder removal fails"
    );
    let retried = h.client.post(format!("{}/api/workspaces/{stuck_id}/discard", h.base)).send().await.unwrap();
    assert_eq!(retried.status(), Status::NO_CONTENT);
    assert!(h.app.workspace(stuck_id).is_err());

    let quiet = create_temp().await;
    let quiet_ws = h.open_workspace(&quiet, None).await;
    let quiet_id = quiet_ws["id"].as_str().unwrap();
    let registry = h._dir.0.join("config/temporary-workspaces.json");
    fs::rename(&registry, registry.with_extension("saved")).unwrap();
    fs::create_dir(&registry).unwrap();
    let failed = h
        .client
        .post(format!("{}/api/workspaces/{quiet_id}/discard", h.base))
        .json(&json!({"onlyIfEmpty": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(failed.status(), Status::INTERNAL_SERVER_ERROR);
    assert_eq!(failed.json::<Value>().await.unwrap()["error"], "temporary_not_found");
    assert!(h.app.workspace(quiet_id).is_err());
}

#[tokio::test]
async fn projects_discard_keeps_folder_on_unconfirmed_native_delete() {
    let h = Harness::new(true).await;
    let res = h.client.post(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap();
    let folder = res.json::<Value>().await.unwrap()["path"].as_str().unwrap().to_owned();
    let ws = h.open_workspace(&folder, None).await;
    let id = ws["id"].as_str().unwrap();
    h.mock.lock().unwrap().sessions = vec![json!({"id":"ses_unconfirmed","location":{"directory":folder}})];
    let res = h.client.post(format!("{}/api/workspaces/{id}/discard", h.base)).send().await.unwrap();
    assert_eq!(h.mock.lock().unwrap().removed, ["ses_unconfirmed"]);
    assert_eq!(res.status(), Status::BAD_GATEWAY);
    assert!(Path::new(&folder).is_dir());
    assert!(h.app.workspace(id).is_ok());
    assert!(h.app.temporary_workspaces.as_ref().unwrap().has(Path::new(&folder)));
}

#[tokio::test]
async fn discard_completes_when_caller_disconnects_mid_flight() {
    let h = Harness::new(true).await;
    let created = h.client.post(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap();
    assert_eq!(created.status(), Status::CREATED);
    let created_body: Value = created.json().await.unwrap();
    let folder = created_body["path"].as_str().unwrap().to_owned();
    fs::write(Path::new(&folder).join("scratch.txt"), "remove me").unwrap();

    let ws = h.open_workspace(&folder, None).await;
    let ws_id = ws["id"].as_str().unwrap().to_owned();

    let reached = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    {
        let mut mock = h.mock.lock().unwrap();
        mock.sessions = vec![
            json!({ "id": "ses_parent", "location": { "directory": folder } }),
            json!({ "id": "ses_child", "parentID": "ses_parent", "location": { "directory": folder } }),
        ];
        mock.on_delete = Some((reached.clone(), release.clone()));
    }

    let sub = h.app.events.subscribe();
    let caller = tokio::spawn(discard(State(h.app.clone()), RoutePath(ws_id.clone()), HeaderMap::new(), Bytes::new()));

    tokio::time::timeout(Duration::from_secs(15), reached.notified())
        .await
        .expect("discard should pause on deleting the first session");
    assert_eq!(h.mock.lock().unwrap().removed, vec!["ses_child"]);
    assert!(Path::new(&folder).exists(), "folder must still exist while paused mid-discard");

    // Simulate an HTTP client disconnect mid-flight by dropping the handler future.
    caller.abort();
    let _ = caller.await;

    release.notify_one();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut deleted_event = false;
    while tokio::time::Instant::now() < deadline {
        for event in h.drain_events(&sub) {
            if event["type"] == "workspace.temporaryChanged" && event["folders"] == json!([]) {
                deleted_event = true;
            }
        }
        if deleted_event && !Path::new(&folder).exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    assert!(deleted_event, "detached discard must finish and emit workspace.temporaryChanged");
    assert_eq!(h.mock.lock().unwrap().removed, vec!["ses_child", "ses_parent"]);
    assert!(!Path::new(&folder).exists(), "detached discard must remove the temporary folder on disk");
    assert!(
        !h.app.temporary_workspaces.as_ref().unwrap().has(Path::new(&folder)),
        "detached discard must unregister the temporary folder"
    );
    assert!(
        h.app.inner.lock().unwrap().workspaces.iter().all(|w| w.id.to_string() != ws_id),
        "detached discard must close the workspace tab"
    );
}

#[tokio::test]
async fn only_if_empty_rejects_non_empty_folder_before_scanning_sessions() {
    let h = Harness::new(true).await;
    let created = h.client.post(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap();
    assert_eq!(created.status(), Status::CREATED);
    let folder = created.json::<Value>().await.unwrap()["path"].as_str().unwrap().to_owned();
    let ws = h.open_workspace(&folder, None).await;
    let ws_id = ws["id"].as_str().unwrap().to_owned();

    // Put a file in the temporary folder and clear recorded session queries.
    fs::write(Path::new(&folder).join("notes.txt"), "keep").unwrap();
    h.mock.lock().unwrap().session_list_queries.clear();

    let res = h
        .client
        .post(format!("{}/api/workspaces/{ws_id}/discard", h.base))
        .json(&json!({ "onlyIfEmpty": true }))
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), Status::CONFLICT);
    assert_eq!(res.json::<Value>().await.unwrap()["error"], "temporary_not_empty");
    assert!(
        h.mock.lock().unwrap().session_list_queries.is_empty(),
        "onlyIfEmpty must reject non-empty folders before scanning all daemon sessions"
    );
}
