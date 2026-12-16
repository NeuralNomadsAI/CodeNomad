use crate::{App, Shared, Workspace, auth, files, opencode, settings};
use axum::http::StatusCode as Status;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use uuid::Uuid;

struct CleanupDir(PathBuf);
impl Drop for CleanupDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn make_app(data_dir: &Path, root_dir: &Path) -> Shared {
    let auth = auth::Auth::new(auth::Settings {
        username: "codenomad".into(),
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
    let (tx, _rx) = tokio::sync::mpsc::channel(1);
    let settings =
        settings::Settings::new(settings::document::Location::resolve(data_dir.join("config.yaml").to_str().unwrap()));
    Arc::new(App::new(
        auth,
        0,
        data_dir.to_path_buf(),
        root_dir.to_path_buf(),
        false,
        settings,
        Value::Null,
        opencode::Native::test_connection(([127, 0, 0, 1], 9).into()),
        PathBuf::new(),
        None,
        files::watch::Watches::new(tx),
    ))
}

fn add_workspace(app: &App, path: &Path) -> Uuid {
    let id = Uuid::new_v4();
    app.inner.lock().unwrap().workspaces.push(Workspace {
        id,
        request_id: None,
        path: path.to_path_buf(),
        name: Some("project".into()),
        status: "running",
        proxy_path: format!("/workspaces/{id}/instance"),
        binary_id: PathBuf::new(),
        binary_label: String::new(),
        created_at: String::new(),
        updated_at: String::new(),
        location: json!({ "directory": path }),
        temporary: None,
    });
    id
}

async fn spawn_router(app: Shared) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, files::routes().merge(crate::search::routes()).with_state(app)).await;
    });
    (format!("http://{addr}"), handle)
}

#[tokio::test]
async fn respect_gitignore_preference_filters_workspace_listing_and_search() {
    let dir = crate::shared::test_dir("files-respect-gitignore");
    let _cleanup = CleanupDir(dir.clone());
    let data_dir = dir.join("data");
    let ws_dir = dir.join("project");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(ws_dir.join(".git")).unwrap();
    std::fs::create_dir_all(ws_dir.join("ignored_dir")).unwrap();
    std::fs::create_dir_all(ws_dir.join("visible_dir")).unwrap();
    std::fs::write(ws_dir.join(".gitignore"), "ignored_dir/\n*.log\n.env\n").unwrap();
    std::fs::write(ws_dir.join(".ignore"), "!.env\n").unwrap();
    std::fs::write(ws_dir.join("ignored_dir").join("hidden-needle.txt"), "hidden").unwrap();
    std::fs::write(ws_dir.join("visible_dir").join("shown-needle.txt"), "shown").unwrap();
    std::fs::write(ws_dir.join("debug.log"), "log").unwrap();
    std::fs::write(ws_dir.join(".env"), "SECRET=1").unwrap();

    let app = make_app(&data_dir, &dir);
    let id = add_workspace(&app, &ws_dir);
    let config_path = app.settings.location.config.clone();
    let (base, server) = spawn_router(app).await;
    let client = reqwest::Client::builder().no_proxy().build().unwrap();
    let files_url = format!("{base}/api/workspaces/{id}/files");
    let search_url = format!("{base}/api/workspaces/{id}/files/search");

    // Default (`respectGitignore` unset -> false): gitignored files and folders stay visible.
    let before_list = client.get(&files_url).send().await.unwrap().json::<Vec<Value>>().await.unwrap();
    fn names(rows: &[Value]) -> Vec<&str> {
        rows.iter().filter_map(|r| r["name"].as_str()).collect()
    }
    assert!(names(&before_list).contains(&"ignored_dir"));
    assert!(names(&before_list).contains(&"debug.log"));
    assert!(names(&before_list).contains(&".env"));
    let before_search =
        client.get(&search_url).query(&[("q", "needle")]).send().await.unwrap().json::<Vec<Value>>().await.unwrap();
    assert!(before_search.iter().any(|r| r["path"] == "ignored_dir/hidden-needle.txt"));

    // Enable `ui.settings.respectGitignore`: workspace listing and `@` search hide gitignored entries,
    // while `.git`, `.gitignore`, direct content reads, and `.ignore` negations in `@` stay intact.
    std::fs::write(&config_path, "ui:\n  settings:\n    respectGitignore: true\n").unwrap();
    let after_list = client.get(&files_url).send().await.unwrap().json::<Vec<Value>>().await.unwrap();
    let after_names = names(&after_list);
    assert!(!after_names.contains(&"ignored_dir"), "{after_names:?}");
    assert!(!after_names.contains(&"debug.log"), "{after_names:?}");
    assert!(!after_names.contains(&".env"), "{after_names:?}");
    assert!(after_names.contains(&".git"), "{after_names:?}");
    assert!(after_names.contains(&".gitignore"), "{after_names:?}");
    assert!(after_names.contains(&"visible_dir"), "{after_names:?}");

    // Listing inside an ignored directory directly also returns empty.
    let inside_ignored = client
        .get(&files_url)
        .query(&[("path", "ignored_dir")])
        .send()
        .await
        .unwrap()
        .json::<Vec<Value>>()
        .await
        .unwrap();
    assert!(inside_ignored.is_empty(), "{inside_ignored:?}");

    // Direct content read of a gitignored file remains accessible.
    let env_content = client.get(format!("{files_url}/content")).query(&[("path", ".env")]).send().await.unwrap();
    assert_eq!(env_content.status(), Status::OK);

    // `@` search hides gitignored files, while `.ignore` negation `!.env` re-includes `.env`.
    let after_search =
        client.get(&search_url).query(&[("q", "needle")]).send().await.unwrap().json::<Vec<Value>>().await.unwrap();
    assert!(!after_search.iter().any(|r| r["path"] == "ignored_dir/hidden-needle.txt"));
    assert!(after_search.iter().any(|r| r["path"] == "visible_dir/shown-needle.txt"));
    let env_search =
        client.get(&search_url).query(&[("q", ".env")]).send().await.unwrap().json::<Vec<Value>>().await.unwrap();
    assert!(env_search.iter().any(|r| r["path"] == ".env"), "{env_search:?}");

    server.abort();
}
