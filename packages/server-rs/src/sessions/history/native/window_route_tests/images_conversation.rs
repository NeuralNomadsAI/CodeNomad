//! The Images conversation of a panel script: found in the database, created through OpenCode.
use super::*;

/// The columns of `session_v2` the pick reads, which the history reads do without.
const COLUMNS: &str = "
ALTER TABLE session_v2 ADD COLUMN parent_id TEXT;
ALTER TABLE session_v2 ADD COLUMN time_archived INTEGER;
ALTER TABLE session_v2 ADD COLUMN metadata TEXT;
";
const MARK: &str = r#"{"codenomad.companion":"design"}"#;

/// One more session of the location, the first created being the last updated.
fn add_session(conn: &Connection, root_str: &str, id: &str, created: i64, metadata: &str) {
    conn.execute(
        "INSERT INTO session_v2(id, project_id, directory, time_created, time_updated, metadata) \
         VALUES(?1, 'prj_1', ?2, ?3, 100000 - ?3, ?4)",
        rusqlite::params![id, storage_directory(root_str), created, metadata],
    )
    .unwrap();
}

fn seed_sessions(conn: &Connection, root_str: &str) {
    seed_default(conn, root_str);
    conn.execute_batch(COLUMNS).unwrap();
}

/// Beside the conversation: an older one, and newer ones the pick leaves out.
fn seed_neighbours(conn: &Connection, root_str: &str) {
    seed_sessions(conn, root_str);
    for (id, created) in
        [("ses_old", 300), ("ses_design", 400), ("ses_archived", 500), ("ses_child", 600), ("ses_other_project", 700)]
    {
        add_session(conn, root_str, id, created, MARK);
    }
    add_session(conn, root_str, "ses_workspace", 800, MARK);
    add_session(conn, root_str, "ses_unmarked", 900, "{}");
    add_session(conn, root_str, "ses_unreadable", 950, "not json");
    conn.execute_batch(
        "UPDATE session_v2 SET time_archived=1 WHERE id='ses_archived';
         UPDATE session_v2 SET parent_id='ses_design' WHERE id='ses_child';
         UPDATE session_v2 SET project_id='prj_2' WHERE id='ses_other_project';
         UPDATE session_v2 SET workspace_id='wrk_1' WHERE id='ses_workspace';",
    )
    .unwrap();
}

/// OpenCode's session creation, and the root `confirm_root` reads back.
pub(super) async fn fake_sessions(state: &MockState, req: Request) -> Response {
    let (method, path) = (req.method().clone(), req.uri().path().to_owned());
    if path == "/api/config" {
        return Json(json!([])).into_response();
    }
    if method == Method::GET {
        let number: usize = path.rsplit('_').next().and_then(|n| n.parse().ok()).unwrap();
        let permissions = state.created.lock().unwrap()[number - 1]["permissions"].clone();
        return Json(json!({ "data": {
            "id": format!("ses_design_{number}"), "projectID": "prj_1", "location": { "directory": state.root },
            "time": { "created": 1000 * number, "updated": 1000 * number }, "permissions": permissions
        } }))
        .into_response();
    }
    let body = axum::body::to_bytes(req.into_body(), 64 * 1024).await.unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap();
    state.creating.notify_one();
    // Slow enough for a second caller to read the database before this conversation is in it.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let mut created = state.created.lock().unwrap();
    created.push(body.clone());
    let id = format!("ses_design_{}", created.len());
    let conn = Connection::open(&state.db).unwrap();
    add_session(&conn, &state.root, &id, 1000 * created.len() as i64, &body["metadata"].to_string());
    Json(json!({ "data": { "id": id } })).into_response()
}

/// A harness with a panel script that may open the Images conversation.
async fn start(label: &str, seed: fn(&Connection, &str)) -> RouteHarness {
    let h = RouteHarness::start(label, seed, vec![SessionReply { updated: 200, revert: None }]).await;
    let panel = json!({ "version": 1, "records": [{
        "manifest": {
            "id": "fixture.images", "name": "Fixture Images", "version": "1.0.0", "apiVersion": 1,
            "author": "Fixture", "license": "MIT", "repository": "https://github.com/fixture/images",
            "permissions": ["session.context", "images.conversation"]
        },
        "files": { "init.js": "module.exports = {};" },
        "digest": "a".repeat(64),
        "enabled": true
    }] });
    fs::write(h.app.data.join("panel-scripts.json"), panel.to_string()).unwrap();
    h
}

/// A navigation read proves the database with the whole deadline; the lookups reuse the proof.
async fn prove(h: &RouteHarness) {
    let window = h.client.post(format!("{}/window", h.base));
    let window = window.json(&json!({ "sessionID": "ses_1", "target": { "kind": "latest" } }));
    assert_eq!(window.send().await.unwrap().status(), Status::OK);
}

async fn panel_call(h: &RouteHarness, method: &str) -> Value {
    panel_call_in(h, method, None).await
}

/// `panel_call` with `session` displayed.
async fn panel_call_in(h: &RouteHarness, method: &str, session: Option<&str>) -> Value {
    let workspace = h.app.inner.lock().unwrap().workspaces[0].id;
    let origin = h.base.split("/api/").next().unwrap();
    let body = json!({
        "instanceId": workspace.to_string(), "digest": "a".repeat(64), "method": method, "sessionID": session,
        "input": null
    });
    let request = h.client.post(format!("{origin}/api/panel-scripts/fixture.images/call")).json(&body);
    let response = request.send().await.unwrap();
    assert_eq!(response.status(), Status::OK, "{method}");
    response.json().await.unwrap()
}

#[tokio::test]
async fn the_last_created_design_root_of_the_location_is_found() {
    let _pool_guard = super::super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = start("images-found", seed_neighbours).await;
    prove(&h).await;

    assert_eq!(panel_call(&h, "conversation.status").await["lookup"], "found");
    let opened = panel_call(&h, "conversation.open").await;
    assert_eq!(opened, json!({ "opened": true, "created": false, "sessionID": "ses_design" }));
    assert!(h.state.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn two_windows_opening_at_once_create_one_design_conversation() {
    let _pool_guard = super::super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = start("images-once", seed_sessions).await;
    prove(&h).await;

    assert_eq!(panel_call(&h, "conversation.status").await["lookup"], "absent");
    let (first, second) = tokio::join!(panel_call(&h, "conversation.open"), panel_call(&h, "conversation.open"));
    assert_eq!(first["sessionID"], second["sessionID"], "{first} {second}");
    assert_ne!(first["created"], second["created"]);
    assert_eq!(
        *h.state.created.lock().unwrap(),
        [json!({
            "title": "Design",
            "metadata": { "codenomad.companion": "design" },
            "location": { "directory": h.state.root },
        })]
    );

    let new = panel_call(&h, "conversation.startNew").await;
    assert_eq!(new["sessionID"], "ses_design_2", "{new}");
}

#[tokio::test]
async fn a_database_that_cannot_be_proven_is_unknown_and_creates_nothing() {
    let _pool_guard = super::super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = start("images-unproven", seed_sessions).await;
    h.state.writes_elsewhere.store(true, Relaxed);

    assert_eq!(panel_call(&h, "conversation.status").await["lookup"], "unknown");
    for method in ["conversation.open", "conversation.startNew"] {
        assert_eq!(panel_call(&h, method).await["opened"], false, "{method}");
    }
    assert!(h.state.created.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_opened_design_conversation_keeps_its_images_out_of_git() {
    let _pool_guard = super::super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = start("images-excluded", seed_sessions).await;
    let root = std::path::Path::new(&h.state.root);
    assert_eq!(crate::git_exec::run(root, &["init", "-q"], 1024).await.unwrap().code, 0);
    let exclude = root.join(".git/info/exclude");
    prove(&h).await;

    assert_eq!(panel_call(&h, "conversation.startNew").await["created"], true);
    // The opening does not wait for Git.
    let listed = || fs::read_to_string(&exclude).unwrap().lines().any(|line| line == ".codenomad/design/");
    tokio::time::timeout(Duration::from_secs(20), async {
        while !listed() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the opening lists the folder");
    let status = panel_call_in(&h, "conversation.status", Some("ses_design_1")).await;
    assert_eq!(status["gitExclusion"], "excluded", "{status}");

    fs::remove_file(&exclude).unwrap();
    fs::create_dir(&exclude).unwrap();
    let status = panel_call_in(&h, "conversation.status", Some("ses_design_1")).await;
    assert_eq!(status["gitExclusion"], "unavailable", "{status}");
}

/// `start`, with new conversations Supervised and the database proven.
async fn start_supervised(label: &str) -> RouteHarness {
    let h = start(label, seed_sessions).await;
    fs::write(&h.app.settings.location.config, "ui:\n  settings:\n    newConversationPermissions: supervised\n")
        .unwrap();
    prove(&h).await;
    h
}

#[tokio::test]
async fn a_caller_that_leaves_during_the_creation_leaves_its_ownership_record() {
    let _pool_guard = super::super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = start_supervised("images-left").await;
    let workspace = h.app.inner.lock().unwrap().workspaces[0].clone();
    let endpoint = h.app.native.endpoint().unwrap();
    let conversation = |mode: &'static str| {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        crate::sessions::pruning::panel_images_conversation(&h.app, &workspace, &endpoint, None, mode, deadline)
    };

    tokio::select! {
        answer = conversation("new") => panic!("answered before OpenCode was asked: {answer:?}"),
        () = h.state.creating.notified() => {}
    }
    // The next opening gets the lock once the creation the caller left is done with it.
    assert_eq!(conversation("open").await.unwrap()["sessionID"], "ses_design_1");
    assert_eq!(h.app.settings.private_state_owner("sessionPermissionBlocks").unwrap().len(), 1);
}

#[tokio::test]
async fn a_supervised_design_conversation_records_its_ownership_once() {
    let _pool_guard = super::super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let h = start_supervised("images-supervised").await;
    let owned = || h.app.settings.private_state_owner("sessionPermissionBlocks").unwrap();

    assert_eq!(panel_call(&h, "conversation.startNew").await["created"], true);
    assert!(h.state.created.lock().unwrap()[0]["permissions"].is_array());
    assert_eq!(owned().values().next().unwrap()["target"]["id"], "ses_design_1");

    let opened = panel_call(&h, "conversation.open").await;
    assert_eq!(opened, json!({ "opened": true, "created": false, "sessionID": "ses_design_1" }));
    assert_eq!(owned().len(), 1, "reopening records nothing more");
}
