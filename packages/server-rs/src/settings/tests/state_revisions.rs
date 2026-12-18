use super::super::*;

fn state_app(dir: &std::path::Path) -> Shared {
    let auth = crate::auth::Auth::new(crate::auth::Settings {
        username: "fixture".into(),
        password: None,
        file: None,
        cookie: "fixture".into(),
        token: false,
        managed_local: false,
        skip: true,
        idle: std::time::Duration::from_secs(60),
        absolute: std::time::Duration::from_secs(60),
    })
    .unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    std::sync::Arc::new(App::new(
        auth,
        0,
        dir.to_owned(),
        dir.to_owned(),
        false,
        Settings::new(Location::resolve(dir.join("config.yaml").to_str().unwrap())),
        Value::Null,
        crate::opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        std::path::PathBuf::new(),
        None,
        crate::files::watch::Watches::new(tx),
    ))
}

#[tokio::test]
async fn authoritative_state_filters_devices_and_revises_lists_independently() {
    use axum::{body::Body, extract::Request};

    let dir = crate::shared::test_dir("device-list-revisions");
    let app = state_app(&dir);
    let read = || {
        read_state(State(app.clone()), Query(vec![("authoritative".into(), "1".into())]), Request::new(Body::empty()))
    };
    let before = read().await.unwrap();
    let tabs = json!({"computer":{"rows":{}}, "01234567-1234-4321-8000-0123456789ab":{"os":"android"}});
    assert!(app.settings.patch(Kind::State, "ui", &json!({"deviceTabs":tabs})).is_ok());
    let devices = read().await.unwrap();
    for header in [SERVER_PROFILES_REVISION, RECENT_FOLDERS_REVISION] {
        assert_eq!(devices.headers()[header], before.headers()[header]);
    }
    let bytes = axum::body::to_bytes(devices.into_body(), 4096).await.unwrap();
    let visible: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(visible["deviceTabs"], json!({"computer":{"rows":{}}}));
    assert_eq!(app.settings.private_state_owner("ui").unwrap()["deviceTabs"], tabs);
    assert!(app.settings.patch(Kind::State, "ui", &json!({"recentFolders":[{"path":"/a"}]})).is_ok());
    let recent = read().await.unwrap();
    assert_eq!(recent.headers()[SERVER_PROFILES_REVISION], before.headers()[SERVER_PROFILES_REVISION]);
    assert_ne!(recent.headers()[RECENT_FOLDERS_REVISION], before.headers()[RECENT_FOLDERS_REVISION]);
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn concurrent_recent_saves_preserve_the_first_commit_and_allow_explicit_replacement() {
    use axum::{body::Body, extract::Request};

    const REVISION: &str = "x-codenomad-recent-folders-revision";
    let dir = crate::shared::test_dir("concurrent-recent-folders");
    let app = state_app(&dir);
    let read = || {
        read_state(State(app.clone()), Query(vec![("authoritative".into(), "1".into())]), Request::new(Body::empty()))
    };
    let save = |value: Value, revision: Option<&axum::http::HeaderValue>| {
        let mut builder = Request::patch("/api/storage/state/ui").header("content-type", "application/json");
        if let Some(revision) = revision {
            builder = builder.header(REVISION, revision);
        }
        patch_state(State(app.clone()), builder.body(Body::from(value.to_string())).unwrap())
    };
    let first = read().await.unwrap();
    let second = read().await.unwrap();
    let a = json!({"recentFolders":[{"path":"/a","extra":1}]});
    let b = json!({"recentFolders":[{"path":"/b"}],"unrelated":false});
    save(json!({"unrelated":true}), None).await.unwrap();
    save(a.clone(), first.headers().get(REVISION)).await.unwrap();
    let stale = save(b, second.headers().get(REVISION)).await.into_response();
    assert_eq!(stale.status(), Status::PRECONDITION_FAILED);
    let saved = app.settings.private_state_owner("ui").unwrap();
    assert_eq!(saved["recentFolders"], a["recentFolders"]);
    assert_eq!(saved["unrelated"], true);
    let fresh = read().await.unwrap();
    let revision = &fresh.headers()[REVISION];
    assert_ne!(revision, &first.headers()[REVISION]);
    save(json!({"recentFolders":[{"path":"/b"}]}), Some(revision)).await.unwrap();
    save(json!({"recentFolders":[]}), None).await.unwrap();
    assert_eq!(app.settings.private_state_owner("ui").unwrap()["recentFolders"], json!([]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn concurrent_server_profile_saves_refuse_the_stale_replacement() {
    use axum::{body::Body, extract::Request, http::Method};
    use tokio_util::sync::CancellationToken;

    let dir = crate::shared::test_dir("concurrent-server-profiles");
    let app = state_app(&dir);
    let read = || {
        read_state(State(app.clone()), Query(vec![("authoritative".into(), "1".into())]), Request::new(Body::empty()))
    };
    let save = |value: Value, revision: Option<&axum::http::HeaderValue>| {
        let mut builder = Request::builder().method(Method::PATCH).header("content-type", "application/json");
        if let Some(revision) = revision {
            builder = builder.header(SERVER_PROFILES_REVISION, revision.clone());
        }
        let mut req = builder.body(Body::from(value.to_string())).unwrap();
        req.extensions_mut().insert(crate::auth::Principal(CancellationToken::new()));
        patch_state(State(app.clone()), req)
    };
    let first = read().await.unwrap();
    let second = read().await.unwrap();
    let first_rev = first.headers().get(SERVER_PROFILES_REVISION);
    let second_rev = second.headers().get(SERVER_PROFILES_REVISION);
    assert_eq!(first_rev, second_rev);
    assert_eq!(save(json!({"unrelated": true}), None).await.unwrap().status(), Status::OK);
    let alpha = json!({"id":"srv-alpha","name":"Alpha","baseUrl":"http://127.0.0.1:8000","ssh":{"host":"alpha"}});
    let beta = json!({"id":"srv-beta","name":"Beta","baseUrl":"http://127.0.0.1:8000","ssh":{"host":"beta"}});
    assert_eq!(save(json!({"remoteServers":[alpha]}), first_rev).await.unwrap().status(), Status::OK);
    assert_eq!(
        save(json!({"remoteServers":[beta]}), second_rev).await.err().unwrap().into_response().status(),
        Status::CONFLICT
    );
    let fresh = read().await.unwrap();
    let revision = fresh.headers().get(SERVER_PROFILES_REVISION);
    assert_eq!(save(json!({"remoteServers":[alpha, beta]}), revision).await.unwrap().status(), Status::OK);
    let saved = app.settings.private_state_owner("ui").unwrap();
    assert_eq!(saved["remoteServers"], json!([alpha, beta]));
    assert_eq!(saved["unrelated"], true);
    let _ = std::fs::remove_dir_all(&dir);
}
