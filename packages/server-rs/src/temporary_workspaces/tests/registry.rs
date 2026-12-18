use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use axum::{
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode as Status},
    response::IntoResponse,
};
use serde_json::{Value, json};

use super::super::{
    TemporaryFolderRegistry,
    handlers::{abandon, create_unique_folder, list},
};
use super::{Harness, TempDir};
use crate::{App, auth, files, opencode::Native, settings};

#[tokio::test]
async fn registry_prunes_missing_and_out_of_root_entries_on_reopen_and_rejects_corrupt_json() {
    let dir = TempDir::new("cn-temp-registry");
    let root = dir.0.join("temporary-workspaces");
    let file = dir.0.join("temporary-workspaces.json");

    let reg = TemporaryFolderRegistry::open(root.clone(), file.clone(), Path::new("")).unwrap();
    let kept = reg.root().join(create_unique_folder(&reg.root_dir).unwrap()).to_string_lossy().into_owned();
    let deleted = reg.root().join(create_unique_folder(&reg.root_dir).unwrap()).to_string_lossy().into_owned();
    // Write a legacy TS-format registry (no sidecar identities file); reopen must adopt and persist identities sidecar.
    fs::write(&file, serde_json::to_string_pretty(&json!({ "folders": [kept, deleted] })).unwrap()).unwrap();
    drop(reg);
    let identities_file = dir.0.join("temporary-workspaces.json.identities");
    let reg = TemporaryFolderRegistry::open(root.clone(), file.clone(), Path::new("")).unwrap();
    assert!(reg.has(Path::new(&kept)));
    assert!(reg.has(Path::new(&deleted)));
    assert!(!reg.has(&dir.0.join("elsewhere")));
    let sidecar: Value = serde_json::from_str(&fs::read_to_string(&identities_file).unwrap()).unwrap();
    assert!(sidecar["identities"].as_object().is_some_and(|m| m.contains_key(&kept) && m.contains_key(&deleted)));

    fs::remove_dir_all(&deleted).unwrap();
    let mut saved: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    saved["folders"].as_array_mut().unwrap().push(json!(dir.0.join("outside-root")));
    fs::write(&file, serde_json::to_string_pretty(&saved).unwrap()).unwrap();

    let reopened = TemporaryFolderRegistry::open(root.clone(), file.clone(), Path::new("")).unwrap();
    assert!(reopened.has(Path::new(&kept)));
    assert!(!reopened.has(Path::new(&deleted)));
    let persisted: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(persisted, json!({ "folders": [kept] }));

    // Rust -> TS -> Rust round-trip: TS rewrites `temporary-workspaces.json` with only `folders`
    // (adding a new TS-created folder), while `kept` is replaced on disk by a different directory.
    // The sidecar preserves `kept`'s original identity proof so reopening prunes `kept` instead of
    // adopting the replacement, while legitimately adopting the brand-new TS folder.
    let ts_created =
        reopened.root().join(create_unique_folder(&reopened.root_dir).unwrap()).to_string_lossy().into_owned();
    drop(reopened);
    drop(reg);
    fs::write(&file, serde_json::to_string_pretty(&json!({ "folders": [kept, ts_created] })).unwrap()).unwrap();
    let parked = dir.0.join("parked-original");
    fs::rename(&kept, &parked).unwrap();
    fs::create_dir(&kept).unwrap();
    let after_roundtrip = TemporaryFolderRegistry::open(root.clone(), file.clone(), Path::new("")).unwrap();
    assert!(
        !after_roundtrip.has(Path::new(&kept)),
        "replaced folder must not be adopted even after TS rewrote folders"
    );
    assert!(after_roundtrip.has(Path::new(&ts_created)), "new TS-created folder must be adopted");
    let persisted_after: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(persisted_after, json!({ "folders": [ts_created] }));
    drop(after_roundtrip);

    // Corrupt sidecar fails closed instead of weakening identity checks.
    fs::write(&identities_file, "{ invalid").unwrap();
    assert!(TemporaryFolderRegistry::open(root.clone(), file.clone(), Path::new("")).is_err());
    let _ = fs::remove_file(&identities_file);

    fs::write(&file, "{ invalid json").unwrap();
    assert!(TemporaryFolderRegistry::open(root, file, Path::new("")).is_err());
}

#[tokio::test]
async fn restricted_scope_disables_out_of_scope_temporary_workspaces_consistently() {
    // config_dir is a sibling of workspace-root, outside app.scope when unrestricted == false.
    let h = Harness::new(false).await;
    assert!(h.app.temporary_workspaces.is_none());

    let meta_body: Value = h.client.get(format!("{}/api/meta", h.base)).send().await.unwrap().json().await.unwrap();
    assert!(!meta_body["capabilities"].as_array().unwrap().iter().any(|c| c == "temporary-workspaces"));

    // GET returns 200 {"folders":[]} (TS routes/temporary-workspaces.ts:38), mutations return 503.
    let listed = h.client.get(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap();
    assert_eq!(listed.status(), Status::OK);
    assert_eq!(listed.json::<Value>().await.unwrap(), json!({ "folders": [] }));

    let create_res = h.client.post(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap();
    assert_eq!(create_res.status(), Status::SERVICE_UNAVAILABLE);
    assert_eq!(create_res.json::<Value>().await.unwrap(), json!({ "error": "Temporary workspaces are unavailable" }));
}

#[tokio::test]
async fn projects_failed_registration_reclaims_empty_allocation() {
    let h = Harness::new(true).await;
    let reg = h.app.temporary_workspaces.as_ref().unwrap();
    fs::create_dir(h._dir.0.join("config/temporary-workspaces.json")).unwrap();
    let res = h.client.post(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap();
    assert_eq!(res.status(), Status::INTERNAL_SERVER_ERROR);
    assert!(reg.list().is_empty());
    assert!(fs::read_dir(reg.root()).unwrap().next().is_none(), "failed create leaked an unregistered folder");
}

#[tokio::test]
async fn projects_reopened_replacement_is_not_temporary() {
    let h = Harness::new(true).await;
    let res = h.client.post(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap();
    let folder = res.json::<Value>().await.unwrap()["path"].as_str().unwrap().to_owned();
    fs::rename(&folder, h._dir.0.join("original")).unwrap();
    fs::create_dir(&folder).unwrap();
    let ws = h.open_workspace(&folder, None).await;
    assert_ne!(ws["temporary"], true, "only the original folder was allocated by CodeNomad");
    assert_eq!(list(State(h.app.clone())).await.0["folders"], json!([]));
    let sub = h.app.events.subscribe();
    let created = h.client.post(format!("{}/api/workspaces/temporary", h.base)).send().await.unwrap();
    let next = created.json::<Value>().await.unwrap();
    let events = h.drain_events(&sub);
    assert!(events.iter().any(|e| e["type"] == "workspace.temporaryChanged" && e["folders"] == json!([next["path"]])));
}

#[tokio::test]
async fn unavailable_registry_returns_empty_list_on_get_and_503_on_mutations() {
    let dir = TempDir::new("cn-temp-unavailable");
    let config_dir = dir.0.join("config");
    fs::create_dir_all(&config_dir).unwrap();
    fs::write(config_dir.join("temporary-workspaces.json"), "not-json").unwrap();

    let auth = auth::Auth::new(auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(4);
    let settings = settings::Settings::new(settings::document::Location::resolve(
        config_dir.join("config.yaml").to_str().unwrap(),
    ));
    let app = Arc::new(App::new(
        auth,
        0,
        dir.0.clone(),
        dir.0.clone(),
        true,
        settings,
        Value::Null,
        Native::connect("opencode").unwrap(),
        PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ));
    assert!(app.temporary_workspaces.is_none());

    let listed = list(State(app.clone())).await.0;
    assert_eq!(listed, json!({ "folders": [] }));

    let abandon_res =
        abandon(State(app), HeaderMap::new(), Bytes::from_static(b"{}")).await.unwrap_err().into_response();
    assert_eq!(abandon_res.status(), Status::SERVICE_UNAVAILABLE);
    let body = axum::body::to_bytes(abandon_res.into_body(), 1024).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({ "error": "Temporary workspaces are unavailable" })
    );
}
