//! `codenomad.session_search` as this server gives it, with no earlier transcript read and no plugin.
use super::{
    binding::{CachedCandidate, EndpointKey},
    binding_cache,
    storage::storage_directory,
};
use crate::{App, Workspace, auth, files, opencode::Native, settings};
use axum::{
    Json, Router,
    extract::{Query, Request},
    http::{Method, StatusCode as Status},
    response::IntoResponse,
    routing::any,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{collections::HashMap, fs, path::PathBuf, sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const SCHEMA: &str = "
CREATE TABLE session_v2(
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL, workspace_id TEXT, directory TEXT NOT NULL, title TEXT,
  revert TEXT, time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL
);
CREATE TABLE session_message(
  id TEXT PRIMARY KEY, session_id TEXT NOT NULL, type TEXT NOT NULL, seq INTEGER NOT NULL,
  time_created INTEGER NOT NULL, time_updated INTEGER NOT NULL, data TEXT NOT NULL
);
CREATE UNIQUE INDEX session_message_session_seq_idx ON session_message(session_id, seq);
CREATE TABLE space(
  space TEXT NOT NULL, key TEXT NOT NULL, value TEXT, revision INTEGER NOT NULL, PRIMARY KEY(space, key)
);
";

#[tokio::test]
async fn the_tool_answers_two_projects_at_once_each_from_its_own_folder() {
    let _pool_guard = super::super::WINDOW_POOL_TEST_LOCK.lock().await;
    let base = dunce::canonicalize(crate::shared::test_dir("session-search-tool")).unwrap();
    let (project, other) = (base.join("project"), base.join("other"));
    for folder in [&project, &other] {
        fs::create_dir_all(folder).unwrap();
    }
    let root = project.to_string_lossy().into_owned();
    let elsewhere = other.to_string_lossy().into_owned();
    let database = base.join("opencode.db");
    {
        let conn = Connection::open(&database).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        for (session, of, message, folder, text) in [
            ("ses_1", "prj_1", "m1", &project, "the needle is here"),
            ("ses_2", "prj_2", "m2", &other, "a needle of another project"),
        ] {
            conn.execute(
                "INSERT INTO session_v2 VALUES(?,?,NULL,?,'Fixture',NULL,100,200)",
                [session.to_owned(), of.to_owned(), storage_directory(&folder.to_string_lossy())],
            )
            .unwrap();
            let data = json!({ "time": { "created": 101 }, "text": text }).to_string();
            conn.execute(
                "INSERT INTO session_message VALUES(?,?,'user',1,101,101,?)",
                [message.to_owned(), session.to_owned(), data],
            )
            .unwrap();
        }
    }
    let database = dunce::canonicalize(&database).unwrap();

    let (folders, written) = ([root.clone(), elsewhere.clone()], database.clone());
    let fake = Router::new().fallback(any(move |request: Request| {
        let (folders, written) = (folders.clone(), written.clone());
        async move {
            // The proof that the database is this daemon's: it stores the value it is given.
            if request.method() == Method::POST && request.uri().path() == "/api/experimental/space/write" {
                let body = axum::body::to_bytes(request.into_body(), 4096).await.unwrap();
                let body: Value = serde_json::from_slice(&body).unwrap();
                let change = &body["changes"][0];
                Connection::open(&written)
                    .unwrap()
                    .execute(
                        "INSERT OR REPLACE INTO space VALUES(?1, ?2, ?3, 1)",
                        [change["space"].as_str(), change["key"].as_str(), change["value"].as_str()],
                    )
                    .unwrap();
                return Json(json!({ "spaces": [{ "revision": 1 }] })).into_response();
            }
            let session = |id: &str, project: &str, directory: &str| {
                json!({ "data": {
                    "id": id, "projectID": project, "location": { "directory": directory },
                    "time": { "created": 100, "updated": 200 }
                } })
            };
            let answer = match request.uri().path() {
                "/api/location" => {
                    let Query(query) = Query::<HashMap<String, String>>::try_from_uri(request.uri()).unwrap();
                    let directory = &query["location[directory]"];
                    let project = if *directory == folders[0] { "prj_1" } else { "prj_2" };
                    json!({ "directory": directory, "project": { "id": project } })
                }
                "/api/session/ses_1" => session("ses_1", "prj_1", &folders[0]),
                "/api/session/ses_2" => session("ses_2", "prj_2", &folders[1]),
                _ => return Status::NOT_FOUND.into_response(),
            };
            Json(answer).into_response()
        }
    }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, fake).await.unwrap() });
    let native = Native::test_connection_with_identity(address, u64::from(std::process::id()), "2.6.7");
    let endpoint = native.endpoint().unwrap();
    let key = EndpointKey {
        url: endpoint.url.to_string(),
        pid: endpoint.pid,
        version: endpoint.version.clone(),
        generation: native.generation(),
    };
    // Where the database is, but not that it is this daemon's.
    binding_cache()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .set_candidate(key, CachedCandidate::Resolved { db_path: database, blobs_dir: None });

    let auth = auth::Auth::new(auth::Settings {
        username: "test".into(),
        password: None,
        file: None,
        cookie: "search_tool_test".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: Duration::from_secs(60),
        absolute: Duration::from_secs(60),
    })
    .unwrap();
    let settings =
        settings::Settings::new(settings::document::Location::resolve(base.join("config.yaml").to_str().unwrap()));
    let (tx, _) = tokio::sync::mpsc::channel(1);
    let app = Arc::new(App::new(
        auth,
        0,
        base.clone(),
        project.clone(),
        false,
        settings,
        json!({}),
        native,
        PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ));
    for (path, directory) in [(project, &root), (other, &elsewhere)] {
        app.inner.lock().unwrap().workspaces.push(Workspace {
            id: Uuid::new_v4(),
            request_id: None,
            path,
            name: None,
            status: "ready",
            proxy_path: String::new(),
            binary_id: PathBuf::new(),
            binary_label: String::new(),
            created_at: crate::now(),
            updated_at: crate::now(),
            location: json!({ "directory": directory }),
            temporary: None,
        });
    }

    let search = |session: &'static str, folder: &str, input: Value| {
        let (app, folder) = (app.clone(), folder.to_owned());
        async move { crate::sessions::search_tool_call(&app, session, &folder, &input, CancellationToken::new()).await }
    };
    let needle = || json!({ "query": "needle" });
    let (one, two) = tokio::join!(search("ses_1", &root, needle()), search("ses_2", &elsewhere, needle()));
    let (one, two) = (one.unwrap(), two.unwrap());
    assert!(one.starts_with("1 hit(s);"), "{one}");
    assert!(one.contains("1970-01-01 project ses_1 \"Fixture\" [user] the needle is here"), "{one}");
    assert!(two.starts_with("1 hit(s);") && two.contains("a needle of another project"), "{two}");
    // A call that came to another folder than the conversation's is refused, as the plugin refuses it.
    assert!(search("ses_1", &elsewhere, needle()).await.is_err());
    for input in [json!({ "query": "needle", "limit": 21 }), json!({ "query": "needle", "since": "2026-02-30" })] {
        assert!(search("ses_1", &root, input).await.unwrap_err().starts_with("Invalid session search input."));
    }
    server.abort();
}
